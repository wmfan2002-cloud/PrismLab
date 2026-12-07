import { EyeOff } from 'lucide-react';
import { ApiError } from '../../../api';
import { ErrorDetail } from '../../../ui';
import type { ActivitySummary, FileChange } from '../../feed/types';
import { useDisclosure, useLazy, useTranscript } from '../context';
import { changeLabel, diffStatText } from '../presentation';
import DiffView from './DiffView';
import { useDiffNoteChannel } from './DiffNoteContext';

/** File list with +/- counts; each diff body is fetched only when that file is expanded. */
export default function FileChangeView({ activity }: { activity: ActivitySummary }) {
  return <div className="file-change-view">
    {activity.files.length ? <ul className="file-list">{activity.files.map((file, index) => <FileRow key={`${index}:${file.path ?? ''}`} activity={activity} file={file} index={index}/>)}</ul>
      : <p className="activity-note">未提供文件清单。</p>}
    {activity.flags.private_file && <p className="activity-note">含私有文件：只显示路径，内容与差异已隐藏。</p>}
  </div>;
}

function FileRow({ activity, file, index }: { activity: ActivitySummary; file: FileChange; index: number }) {
  const [open, toggle] = useDisclosure(`${activity.id}#file:${index}`);
  const { loaders } = useTranscript();
  const readable = !file.hidden && !!file.detail_id && !!loaders.detail;
  const stat = diffStatText(file);
  const path = file.path ?? '路径已隐藏';
  return <li className="file-row">
    <div className="file-row-head">
      <span className={`file-change-kind ${file.change}`}>{changeLabel(file.change)}</span>
      <code className="file-path" title={path}>{path}</code>
      {stat && <span className="file-stat">{stat}</span>}
      {file.hidden ? <span className="file-hidden"><EyeOff size={13} aria-hidden/>内容已隐藏</span>
        : readable ? <button type="button" className="text-button" aria-expanded={open} onClick={toggle}>{open ? '收起差异' : '查看差异'}</button>
        : <span className="file-hidden">未提供差异</span>}
    </div>
    {open && readable && <DiffPanel activity={activity} detailId={file.detail_id!} label={path} notePath={file.path}/>}
  </li>;
}

/** Diffs of the Run shown in its own view take line notes; elsewhere (and for unnamed files) the diff stays read-only. */
function DiffPanel({ activity, detailId, label, notePath }: { activity: ActivitySummary; detailId: string; label: string; notePath: string | null }) {
  const { loaders } = useTranscript(); const load = loaders.detail!;
  const channel = useDiffNoteChannel(activity);
  const notes = channel && notePath ? { channel, activityId: activity.id, path: notePath } : undefined;
  const diff = useLazy(async () => {
    const value = await load(activity.id, detailId);
    if (value.id !== detailId || value.kind !== 'diff' || value.file_path !== label) throw new ApiError('diff_scope_mismatch', '返回的差异不属于所选文件，请重新读取。', 409);
    return value;
  }, `${activity.id}:${detailId}:${activity.rev}`, true);
  const saved = diff.value?.id === detailId && diff.value.file_path === label ? diff.value : undefined;
  return <>
    {diff.status === 'error' && <div className="activity-error" role="alert"><span>差异没有载入，请重试。</span><button type="button" className="text-button" onClick={diff.start}>重试</button><ErrorDetail text={diff.error}/></div>}
    {saved ? <>{!diff.isCurrent && <p className="activity-note">以下为上次读取的差异，{diff.status === 'error' ? '新版本尚未读到。' : '正在更新…'}</p>}<DiffView text={saved.text} truncated={saved.truncated} label={label} notes={notes}/></>
      : diff.status !== 'error' && <p className="activity-note">正在读取差异…</p>}
  </>;
}
