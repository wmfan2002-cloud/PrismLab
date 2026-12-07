import type { ActivityField, ActivityFlags } from '../../feed/types';
import { instanceName } from '../../labels';
import { taskName } from '../../taskPresentation';
import type { AgentInstance, WorkerCard } from '../../types';
import { INSTANCE_FIELDS } from '../presentation';
import FieldIdPopover, { compactFieldId } from './FieldIdPopover';

const COMPACT_ID_FIELDS = ['资料', '提交', '标识', '分页游标', '成果游标'];

/**
 * Whitelisted input fields only. Hidden fields keep their key and show "已隐藏"; values are never revealed.
 * `flags.hidden_fields` beyond the fields already marked hidden are reported as a count, without names.
 * With `instances` (Lab collaboration tools only), reference fields show human labels or compact ID tokens
 * with an inline info/copy icon popover instead of nested disclosure tables.
 */
export default function FieldsView({ fields, flags, emptyLabel = '参数未展示', hideWhenEmpty = false, instances, workers = [] }: { fields: ActivityField[]; flags?: ActivityFlags; emptyLabel?: string; hideWhenEmpty?: boolean; instances?: AgentInstance[]; workers?: WorkerCard[] }) {
  const referenceDisplay = (field: ActivityField): { text: string; mono: boolean } | null => {
    if (!instances || field.value === null || field.hidden) return null;
    if (INSTANCE_FIELDS.includes(field.label)) {
      return instances.some(item => item.instance_id === field.value)
        ? { text: instanceName(instances, field.value, '执行者'), mono: false }
        : null;
    }
    if (field.label === '任务') {
      const worker = workers.find(item => item.task_id === field.value);
      return worker
        ? { text: taskName(worker), mono: false }
        : { text: compactFieldId(field.value), mono: true };
    }
    if (field.label === '运行') {
      const worker = workers.find(item => item.run_id === field.value);
      return worker
        ? { text: `${taskName(worker)} · 要求 r${worker.revision}`, mono: false }
        : { text: compactFieldId(field.value), mono: true };
    }
    if (COMPACT_ID_FIELDS.includes(field.label)) {
      return { text: compactFieldId(field.value), mono: true };
    }
    return null;
  };
  const marked = fields.filter(field => field.hidden).length;
  const omitted = Math.max(0, (flags?.hidden_fields ?? 0) - marked);
  if (!fields.length && !omitted && !flags?.unsupported_shape) {
    return hideWhenEmpty || !emptyLabel ? null : <p className="activity-note">{emptyLabel}</p>;
  }
  return <div className="activity-fields">
    {fields.length > 0 && <dl>{fields.map((field, index) => {
      const ref = referenceDisplay(field);
      return <div key={`${index}:${field.label}`}>
        <dt>{field.label}</dt>
        <dd>{field.hidden
          ? <span className="field-hidden">已隐藏</span>
          : field.value === null
            ? <span className="field-empty">未提供</span>
            : ref
              ? <span className="field-ref-inline">
                  {ref.mono
                    ? <code className="field-id-short">{ref.text}</code>
                    : <span className="field-instance">{ref.text}</span>}
                  <FieldIdPopover label={field.label} value={field.value} />
                </span>
              : <code>{field.value}</code>}</dd>
      </div>;
    })}</dl>}
    {omitted > 0 && <p className="activity-note">另有 {omitted} 项参数未展示</p>}
    {flags?.unsupported_shape && <p className="activity-note">参数格式暂不支持展示，已隐藏</p>}
  </div>;
}
