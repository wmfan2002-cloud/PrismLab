import { useState } from 'react';
import { Copy, ExternalLink } from 'lucide-react';
import { sanitizeExternalHttpUrl } from '../chat/htmlRenderGuard';
import { Button, Field, Tag } from '../ui';
import { PLATFORM, SHELL } from './labels';
import type { CatalogPlatform, InstallGuide } from './types';

export type InstallPlatform = Exclude<CatalogPlatform, 'any'>;

/** Only bounded uncertainty clauses move to details; every actual prerequisite stays on the installation path. */
function prerequisites(items: string[]) {
  const required: string[] = []; const notes: string[] = [];
  for (const item of items) {
    const parts = item.split('；').map(part => part.trim()).filter(Boolean);
    for (const part of parts) {
      if (/^(?:官方未写其它二进制安装前置条件|CLI 其它前置条件官方未写明)$/.test(part)) notes.push(part);
      else if (part.endsWith('（官方未写最低版本）')) { required.push(part.slice(0, -'（官方未写最低版本）'.length)); notes.push(part); }
      else required.push(part);
    }
  }
  return { required, notes };
}

function GuideCard({ guide }: { guide: InstallGuide }) {
  const [copied, setCopied] = useState(''); const copyable = guide.status === 'verified' && !!guide.command;
  const community = guide.source_kind === 'community';
  const facts = prerequisites(guide.prerequisites);
  const safeSourceUrl = sanitizeExternalHttpUrl(guide.source_url);
  async function copy() {
    try { await navigator.clipboard.writeText(guide.command!); setCopied('已复制'); }
    catch { setCopied('无法访问剪贴板，请手动选择命令复制。'); }
  }
  return <div className="settings-guide">
    <header><strong>{guide.method}</strong>{!guide.method.toLocaleLowerCase().includes(SHELL[guide.shell].toLocaleLowerCase()) && <Tag>{SHELL[guide.shell]}</Tag>}</header>
    {copyable ? <><pre aria-label={`${SHELL[guide.shell]} 安装命令`}><code>{guide.command}</code></pre>
      <div className="button-row"><Button size="sm" icon={<Copy size={14}/>} onClick={() => void copy()}>复制命令</Button>{copied && <span className="choice-help" role="status">{copied}</span>}</div></>
      : <p className="choice-help">{community ? '请按桥接项目说明自行安装。' : '此方式尚未核实，不提供命令；请参考官方说明。'}</p>}
    {(guide.executes_remote_script || guide.administrator === 'required' || facts.required.length > 0) && <ul className="settings-guide-facts">
      {guide.executes_remote_script && <li className="settings-warning-text">会下载并执行远程脚本，运行前请先阅读官方说明。</li>}
      {guide.administrator === 'required' && <li>需要管理员权限</li>}
      {facts.required.map(item => <li key={item}>{item}</li>)}
    </ul>}
    {safeSourceUrl ? (
      <a className="settings-source" href={safeSourceUrl} target="_blank" rel="noreferrer noopener">
        {community ? '开源桥接项目说明' : '官方安装说明'}
        <ExternalLink size={14} aria-hidden />
      </a>
    ) : null}
    <details className="settings-guide-source"><summary>来源详情</summary>
      <p>{guide.status === 'verified' ? `已核实 · ${guide.checked_at}` : `未核实 · ${guide.checked_at}`}</p>
      {guide.administrator !== 'required' && <p>{guide.administrator === 'not_required' ? '不需要管理员权限' : '是否需要管理员权限未知'}</p>}
      {facts.notes.map(item => <p key={item}>{item}</p>)}
    </details>
  </div>;
}

/** Shared read-only installation guidance; copying never executes a command. */
export default function AgentInstallGuides({ guides, platform, onPlatform }: {
  guides: InstallGuide[]; platform: InstallPlatform; onPlatform: (platform: InstallPlatform) => void;
}) {
  const available = guides.filter(guide => guide.platform === platform || guide.platform === 'any');
  return <div className="agent-directory-disclosure-body agent-directory-install-body">
    <Field label="安装指引平台"><select value={platform} onChange={event => onPlatform(event.target.value as InstallPlatform)}>{Object.entries(PLATFORM).map(([value, label]) => <option key={value} value={value}>{label}</option>)}</select></Field>
    {available.length !== 1 && <p className="agent-directory-detail-note">{available.length ? `${PLATFORM[platform]} · ${available.length} 种安装方式` : `没有 ${PLATFORM[platform]} 的安装指引`}</p>}
    {available.length ? available.map(guide => <GuideCard key={`${guide.platform}-${guide.shell}-${guide.method}`} guide={guide}/>)
      : <p className="choice-help">目录中没有此平台经核实的安装方式。</p>}
  </div>;
}
