import type { AttemptObservation } from './api';

const CHANNEL: Record<Exclude<AttemptObservation['attribution'], 'lab_channel'>, string> = {
  no_lab_channel: '本机外部配置（未使用 Lab 渠道）',
  drifted: '本机外部配置/未知（Lab 渠道字段已在外部修改）',
  channel_changed: '本机外部配置/未知（渠道已保存新版本，尚未重新应用）',
  private_profile: 'Lab 私有配置（不受渠道写入影响）',
  unavailable: '未知（渠道管理不可用）',
  unknown: '未知',
};

/**
 * One line "渠道 · 模型（原生确认/请求）" for a launch attempt: the channel it was
 * attributed to, and the model as the native handshake confirmed it, as Lab
 * requested it, or as the channel configured it — otherwise default/unknown.
 */
export function observationLine(observation: AttemptObservation | null | undefined): string {
  if (!observation) return '未记录（此尝试早于渠道观察）';
  const channel = observation.attribution === 'lab_channel'
    ? `Lab 渠道「${observation.channel_label ?? observation.channel_id ?? '未命名'}」${observation.base_host ? `（${observation.base_host}）` : ''}`
    : CHANNEL[observation.attribution] ?? '未知';
  const model = observation.observed_model ? `${observation.observed_model}（原生确认）`
    : observation.requested_model ? `${observation.requested_model}（请求）`
      : observation.channel_model ? `${observation.channel_model}（渠道配置）`
        : '默认/未知';
  return `${channel} · ${model}`;
}
