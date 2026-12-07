import { describe, expect, it } from 'vitest';
import { observationLine } from './attemptObservation';
import { observation } from './test/fixtures';

describe('observationLine', () => {
  it('names the attributed channel and the model by how it is known', () => {
    expect(observationLine(observation)).toBe('Lab 渠道「研究渠道」（vendor.example） · native-model（原生确认）');
    expect(observationLine({ ...observation, observed_model: null })).toBe('Lab 渠道「研究渠道」（vendor.example） · channel-model（请求）');
    expect(observationLine({ ...observation, observed_model: null, requested_model: null })).toBe('Lab 渠道「研究渠道」（vendor.example） · channel-model（渠道配置）');
    expect(observationLine({ ...observation, channel_label: null, base_host: null, observed_model: null, requested_model: null, channel_model: null })).toBe('Lab 渠道「research」 · 默认/未知');
    expect(observationLine({ ...observation, channel_label: null, channel_id: null })).toContain('「未命名」');
  });

  it('never attributes a channel outside the Lab channel case', () => {
    const outside = { ...observation, channel_label: null, channel_id: null, base_host: null, channel_model: null, requested_model: null, observed_model: null };
    expect(observationLine({ ...outside, attribution: 'no_lab_channel' })).toBe('本机外部配置（未使用 Lab 渠道） · 默认/未知');
    expect(observationLine({ ...outside, attribution: 'drifted' })).toBe('本机外部配置/未知（Lab 渠道字段已在外部修改） · 默认/未知');
    expect(observationLine({ ...outside, attribution: 'channel_changed', requested_model: 'pinned' })).toBe('本机外部配置/未知（渠道已保存新版本，尚未重新应用） · pinned（请求）');
    expect(observationLine({ ...outside, attribution: 'private_profile' })).toBe('Lab 私有配置（不受渠道写入影响） · 默认/未知');
    expect(observationLine({ ...outside, attribution: 'unavailable' })).toBe('未知（渠道管理不可用） · 默认/未知');
    expect(observationLine({ ...outside, attribution: 'unknown' })).toBe('未知 · 默认/未知');
    expect(observationLine({ ...outside, attribution: 'future' as never })).toBe('未知 · 默认/未知');
    expect(observationLine(null)).toBe('未记录（此尝试早于渠道观察）');
    expect(observationLine(undefined)).toBe('未记录（此尝试早于渠道观察）');
  });
});
