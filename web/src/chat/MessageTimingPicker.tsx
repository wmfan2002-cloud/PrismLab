import { useId } from 'react';
import type { MessageTiming } from './types';

export default function MessageTimingPicker({ value, onChange, currentAvailable, disabled = false, compact = false }: {
  value: MessageTiming;
  onChange: (value: MessageTiming) => void;
  currentAvailable: boolean;
  disabled?: boolean;
  compact?: boolean;
}) {
  const id = useId();
  return <div className={`message-timing${compact ? ' is-compact' : ''}`}>
    <fieldset className={`composer-timing-track${compact ? ' is-compact' : ''}`}>
      <legend className="sr-only">消息送达轮次</legend>
      <label className={value === 'next' ? 'selected' : ''} title="下轮送达">
        <input type="radio" name={`${id}-timing`} checked={value === 'next'} onChange={() => onChange('next')} disabled={disabled}/>
        <span>下轮</span>
      </label>
      <label className={`${value === 'current' ? 'selected' : ''}${!currentAvailable ? ' unavailable' : ''}`} title={currentAvailable ? '插入当前轮' : '当前轮暂不可插入'}>
        <input type="radio" name={`${id}-timing`} checked={value === 'current'} onChange={() => onChange('current')} disabled={disabled || !currentAvailable}/>
        <span>当前轮</span>
      </label>
    </fieldset>
    {!compact && value === 'current' && !currentAvailable && <p className="choice-help" role="status">当前轮暂不可插入，草稿已保留。</p>}
  </div>;
}
