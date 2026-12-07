import type { Run } from './api';
import TechnicalDetails from './chat/TechnicalDetails';
import { instanceName } from './chat/labels';
import type { AgentInstance } from './chat/types';
import { Notice } from './ui';

function versions(revisions: number[] | undefined) {
  return revisions === undefined ? '未提供记录' : revisions.length ? revisions.map(number => `r${number}`).join('、') : '尚未登记';
}

export default function RunRevisionFacts({ run, instances = [], showIdentifiers = true, collapsed = false }: { run: Run; instances?: AgentInstance[]; showIdentifiers?: boolean; collapsed?: boolean }) {
  const facts = <dl className="fact-list run-revision-facts" aria-label="本运行修订事实">
    {run.coordinator_id !== undefined && <div><dt>派发时项目助手</dt><dd>{instanceName(instances, run.coordinator_id)}{showIdentifiers && !collapsed && <TechnicalDetails values={{ '项目助手 ID': run.coordinator_id }}/>}</dd></div>}
    <div><dt>已授权修订</dt><dd>{versions(run.authorized_revisions)}</dd></div>
    <div><dt>原生输入确认</dt><dd>{versions(run.delivered_revisions)}</dd></div>
    <div><dt>实际采用修订</dt><dd>{versions(run.adopted_revisions)}</dd></div>
    {collapsed && showIdentifiers && <><div><dt>运行 ID</dt><dd><code>{run.id}</code></dd></div><div><dt>助手 ID</dt><dd><code>{run.instance_id}</code></dd></div>{run.coordinator_id && <div><dt>项目助手 ID</dt><dd><code>{run.coordinator_id}</code></dd></div>}</>}
  </dl>;
  return <>{collapsed ? <details className="technical-details run-revision-details"><summary>修订与运行标识</summary>{facts}</details> : facts}{run.withdrawal && <Notice tone="warning" icon={false} detail={run.withdrawal.reason}>派发已撤回（未开工），原运行记录保留。</Notice>}</>;
}
