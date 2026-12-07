import { FileCog, KeyRound, Lock, Pencil, Plus, PlugZap, Trash2 } from 'lucide-react';
import { newId } from '../api';
import ModelBrandIcon, { resolveModelBrand } from '../chat/ModelBrandIcon';
import { Button, EmptyState, IconButton, Modal, ModalFooter, Tag } from '../ui';
import type { AgentConfigApi, AgentConfigError } from './api';
import { AUTH, PROTOCOL } from './labels';
import { MagpieIcon, isMagpieChannel } from './MagpieIcon';
import type { ApiProtocol, ChannelView, DeleteChannelReceipt } from './types';
import { useWrite } from './useWrite';
import { WriteStatus } from './WriteStatus';
import ChannelModelList from './ChannelModelList';

const SHORT_PROTOCOL: Record<ApiProtocol, string> = {
  'anthropic-messages': 'Anthropic',
  'openai-responses': 'Responses',
  'openai-chat': 'OpenAI Chat',
};

function ChannelBrandGlyph({ channel }: { channel: ChannelView }) {
  if (isMagpieChannel(channel)) {
    return <MagpieIcon size={16} />;
  }
  const brandCandidate = channel.default_model || channel.models[0]?.id || channel.provider_label;
  if (resolveModelBrand(brandCandidate)) {
    return <ModelBrandIcon model={brandCandidate} size={16} fallback="none" />;
  }
  return <KeyRound size={15} aria-hidden="true" />;
}

export function DeleteChannelDialog({ api, channel, usedBy, connected, onClose, onDone, onFailure }: {
  api: AgentConfigApi; channel: ChannelView; usedBy: string[]; connected: boolean; onClose: () => void; onDone: (receipt: DeleteChannelReceipt) => void; onFailure?: (error: AgentConfigError) => void;
}) {
  const write = useWrite(api, onFailure);
  function remove() {
    if (!connected || write.locked || usedBy.length) return;
    const body = { command_id: newId('command'), expected_version: channel.version };
    write.run(body.command_id, client => client.deleteChannel(channel.id, body), operation => operation.kind === 'channel_delete' && operation.receipt.command_id === body.command_id ? operation.receipt : null, onDone);
  }
  return <Modal title={`删除渠道 · ${channel.name}`} onClose={onClose} closeDisabled={write.locked}>
    <div className="modal-body">
      {usedBy.length ? <p>此渠道正被 {usedBy.join('、')} 使用，不能删除；请先切换渠道、恢复原配置或停止管理。</p>
        : <p>渠道和保存的密钥删除后无法恢复；Agent 本机配置和原值备份会保留。</p>}
      <WriteStatus write={write} summary={write.error?.code === 'active_channel' ? '渠道仍在使用，请先切换、恢复或停止管理。' : write.error?.code === 'version_conflict' ? '渠道已在别处修改，请关闭后刷新再删除。' : '删除失败，请重试。'}/>
    </div>
    <ModalFooter><Button variant="secondary" onClick={onClose} disabled={write.locked}>取消</Button><Button variant="danger" busy={write.busy} disabled={!connected || write.locked || usedBy.length > 0} onClick={remove}>删除渠道</Button></ModalFooter>
  </Modal>;
}

/** Saved reusable API channel library with brand icons, protocol badges, masked keys, and usage chips. */
export function ChannelList({ channels, usage, connected, selectedId, onSelect, onCreate, onEdit, onDelete, onTest, onUse }: {
  channels: ChannelView[]; usage: (id: string) => string[]; connected: boolean; onCreate: () => void;
  selectedId: string | null; onSelect: (id: string) => void;
  onEdit: (channel: ChannelView) => void; onDelete: (channel: ChannelView) => void; onTest: (channel: ChannelView) => void; onUse: (channel: ChannelView) => void;
}) {
  if (!channels.length) return <EmptyState compact icon={<KeyRound size={28}/>} title="还没有渠道" action={<Button variant="primary" icon={<Plus size={14}/>} disabled={!connected} onClick={onCreate}>新建渠道</Button>}/>;
  const selected = channels.find(channel => channel.id === selectedId) ?? channels[0];
  const used = usage(selected.id);
  const keyMissing = (channel: ChannelView) => channel.auth !== 'none' && !channel.key_mask;
  return <div className="channel-workspace">
    <div className="channel-master"><ul className="channel-master-list" aria-label="渠道列表">{channels.map(channel => {
      const usedBy = usage(channel.id);
      const hasKey = channel.auth !== 'none' && Boolean(channel.key_mask);
      return <li key={channel.id}><article aria-label={`渠道 ${channel.name}`}>
        <button type="button" data-channel-id={channel.id} aria-label={`查看渠道 ${channel.name}`} aria-current={selected.id === channel.id ? 'true' : undefined} onClick={() => onSelect(channel.id)}>
          <span className="channel-master-icon"><ChannelBrandGlyph channel={channel} /></span>
          <span className="channel-master-name">
            <span className="channel-master-title-row">
              <strong>{channel.name}</strong>
              {usedBy.length > 0 && <span className="channel-master-usage">使用中</span>}
            </span>
            <small className="channel-master-meta">
              <span className="channel-protocol-badge" title={PROTOCOL[channel.protocol]}>{SHORT_PROTOCOL[channel.protocol]}</span>
              <span className="channel-meta-count tabular-nums">{channel.models.length} 个模型</span>
              {hasKey ? (
                <span className="channel-master-key-state">
                  <Lock size={11} aria-hidden="true" />
                  <span>已保存密钥</span>
                </span>
              ) : keyMissing(channel) ? (
                <span className="channel-master-warning">未保存密钥</span>
              ) : (
                <span className="channel-master-key-state">无需密钥</span>
              )}
            </small>
            {usedBy.length > 0 && (
              <span className="channel-master-usage-chips" aria-label={`使用中的 Agent：${usedBy.join('、')}`}>
                {usedBy.slice(0, 2).map(name => (
                  <span key={name} className="channel-master-usage-chip">{name}</span>
                ))}
                {usedBy.length > 2 && <span className="channel-master-usage-chip tabular-nums">+{usedBy.length - 2}</span>}
              </span>
            )}
          </span>
        </button>
      </article></li>;
    })}</ul></div>
    <section className="channel-detail" aria-label={`渠道详情 ${selected.name}`}>
      <header className="channel-detail-heading">
        <div className="channel-detail-title-group">
          <span className="channel-detail-icon"><ChannelBrandGlyph channel={selected} /></span>
          <div className="channel-detail-title-copy">
            <h3>{selected.name}</h3>
            <div className="channel-detail-heading-meta">
              <span className="channel-detail-protocol-badge">{PROTOCOL[selected.protocol]}</span>
              {selected.provider_label !== selected.name && <p>{selected.provider_label}</p>}
              {selected.auth !== 'none' && selected.key_mask && (
                <span className="channel-detail-key-badge">
                  <Lock size={11} aria-hidden="true" />
                  <span>已保存密钥</span>
                </span>
              )}
            </div>
          </div>
        </div>
        <Button icon={<Pencil size={14}/>} aria-label={`编辑 ${selected.name}`} disabled={!connected} onClick={() => onEdit(selected)}>编辑</Button>
      </header>
      <section className="channel-detail-section" aria-label="连接信息"><div className="channel-detail-section-head"><h4>连接信息</h4><Button size="sm" icon={<PlugZap size={14}/>} aria-label={`测试连通 ${selected.name}`} disabled={!connected} onClick={() => onTest(selected)}>测试连通</Button></div><dl className="settings-facts channel-facts">
        <div><dt>协议</dt><dd>{PROTOCOL[selected.protocol]}</dd></div>
        <div><dt>端点</dt><dd><code>{selected.base_url}</code></dd></div>
        <div><dt>认证</dt><dd className="channel-auth-value"><span>{AUTH[selected.auth]}</span>{selected.auth === 'none' ? null : selected.key_mask ? <span className="channel-key-state"><Lock size={12} aria-hidden="true"/><span>密钥已保存</span>{' '}<code>{selected.key_mask}</code></span> : <span className="settings-warning-text">未保存密钥</span>}</dd></div>
        <div><dt>检查代理</dt><dd className="settings-check-route">{selected.http_proxy ? <code>{selected.http_proxy}</code> : '直连'}</dd></div>
        {Object.keys(selected.header_masks ?? {}).length > 0 && <div><dt>请求头</dt><dd className="channel-header-masks">{Object.entries(selected.header_masks ?? {}).map(([name, mask]) => <span key={name}><code>{name}</code><code>{mask}</code></span>)}</dd></div>}
      </dl></section>
      <section className="channel-detail-section" aria-label="渠道模型">
        <div className="channel-detail-section-head">
          <h4>模型 <span>{selected.models.length}</span></h4>
          {selected.default_model && (
            <span className="channel-default-model-chip" title={`默认模型：${selected.default_model}`}>
              <ModelBrandIcon model={selected.default_model} size={13} />
              <code>{selected.default_model}</code>
            </span>
          )}
        </div>
        <ChannelModelList key={selected.id} models={selected.models} defaultModel={selected.default_model}/>
        {!selected.models.length && <Button size="sm" variant="quiet" icon={<Plus size={14}/>} disabled={!connected} onClick={() => onEdit(selected)}>添加模型</Button>}
      </section>
      <section className="channel-detail-section channel-agent-application" aria-label="已应用的 Agent"><div><h4>Agent 使用情况</h4>{used.length ? <div className="channel-applied-list">{used.map(name => <Tag key={name} tone="available">{name} 使用中</Tag>)}</div> : <p>尚未写入任何 Agent。</p>}</div><Button icon={<FileCog size={14}/>} aria-label={`用于 Agent ${selected.name}`} disabled={!connected} onClick={() => onUse(selected)}>用于 Agent</Button></section>
      <footer className="channel-detail-maintenance"><span>渠道版本 v{selected.version}</span><IconButton label={`删除 ${selected.name}`} className="danger-text" icon={<Trash2 size={16}/>} disabled={!connected} onClick={() => onDelete(selected)}/></footer>
    </section>
  </div>;
}
