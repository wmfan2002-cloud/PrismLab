import type { ActivitySummary } from '../../feed/types';
import { useTranscript } from '../context';
import FieldsView from './FieldsView';
import OutputBlock from './OutputBlock';

/** Recorded Lab tool input/output with navigation to its related task. */
export default function LabToolView({ activity }: { activity: ActivitySummary }) {
  const { onOpenTask, onOpenRun, instances, workers } = useTranscript();
  const taskId = activity.task_id; const runId = activity.run_id;
  const open = taskId && (runId && onOpenRun ? () => onOpenRun(taskId, runId) : onOpenTask ? () => onOpenTask(taskId) : null);
  return <div className="lab-tool-view">
    <FieldsView fields={activity.input} flags={activity.flags} instances={instances} workers={workers}/>
    <OutputBlock activity={activity}/>
    {open && <button type="button" className="text-button" onClick={open}>查看相关任务</button>}
  </div>;
}
