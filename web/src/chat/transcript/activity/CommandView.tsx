import type { ActivitySummary, TurnState } from '../../feed/types';
import { useTranscript } from '../context';
import { activityDuration } from '../presentation';
import FieldsView from './FieldsView';
import OutputBlock from './OutputBlock';
import MessageActions from '../../MessageActions';

/** Borderless terminal block: `$ command` with inline exit code pill & duration right on the header row. */
export default function CommandView({ activity, turnState }: { activity: ActivitySummary; turnState: TurnState | null }) {
  const { instances } = useTranscript();
  const claude = instances.find(item => item.instance_id === activity.instance_id)?.runtime === 'claude';
  const pending = activity.status === 'started';
  const finished = activity.status === 'completed' || activity.status === 'failed';
  const duration = activityDuration(activity);
  // The row summary is shortened. The terminal and copy action use the whitelisted command field, when present.
  const commandField = activity.input.find(field => field.label === '命令');
  const command = commandField ? commandField.hidden ? null : commandField.value : activity.summary;
  const extra = activity.input.filter(field => field.hidden || field !== commandField && field.value !== command);
  const empty = pending ? claude ? '原生不提供实时输出，结束后显示结果' : '等待输出…' : finished ? '无输出' : '未收到输出';
  return <div className="command-view">
    <div className="terminal terminal-borderless">
      <div className="terminal-line">
        <span className="terminal-prompt" aria-hidden>$</span>
        <code>{command || '命令未展示'}</code>
        <span className="terminal-header-meta">
          {activity.exit_code !== null
            ? <span className={`exit-badge ${activity.exit_code === 0 ? 'ok' : 'bad'}`} title={`退出码 ${activity.exit_code}`}>exit {activity.exit_code}</span>
            : finished && <span className="exit-badge unknown">退出码未报告</span>}
          {duration && <span className="terminal-duration" title={`耗时 ${duration.text}（${duration.source}）`}>{duration.text}</span>}
          {command && <MessageActions text={command} label="复制命令"/>}
        </span>
      </div>
      {activity.cwd && <div className="terminal-cwd">工作目录 <code>{activity.cwd}</code></div>}
      <OutputBlock activity={activity} follow={pending && turnState === 'running'} emptyLabel={empty}/>
    </div>
    {extra.length > 0 && <FieldsView fields={extra} flags={activity.flags}/>}
  </div>;
}
