import { render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import { instances, runtimeOption } from '../test/chatFixtures';
import EffortPopover from './EffortPopover';
import EffortSteppedSlider from './EffortSteppedSlider';
import {
  buildEffortChoices,
  channelModelEffortOptions,
  computeEffortAvailability,
  effortBarLabel,
  effortHeadlineLabel,
  effortOptionsForModel,
  effortVisualTier,
  formatEffortDisplay,
  shortEffortCaption,
} from './effortHelpers';
import { controlsForModel } from './runtimeControls';
import { canonicalEffortToken, modelEffortLabel } from './modelPreferences';

const CHINESE_EFFORT_NAMES = ['关', '极低', '低', '中', '高', '很高', '最高', '极高', '超高', '自动', '关闭推理', '持久', '超深', '默认'];

const CANONICAL_CASES: [string, string][] = [
  ['off', 'off'],
  ['none', 'none'],
  ['disabled', 'off'],
  ['minimal', 'minimal'],
  ['low', 'low'],
  ['medium', 'medium'],
  ['med', 'medium'],
  ['mid', 'medium'],
  ['high', 'high'],
  ['xhigh', 'xhigh'],
  ['max', 'max'],
  ['ultra', 'ultra'],
  ['persistent', 'persistent'],
  ['ultrathink', 'ultrathink'],
  ['auto', 'auto'],
  ['default', 'default'],
  ['HIGH', 'high'],
  ['Med', 'medium'],
  ['Auto', 'auto'],
  ['MAX', 'max'],
];

describe('canonical English effort tokens', () => {
  it.each(CANONICAL_CASES)('normalizes %s -> %s across shortEffortCaption and modelEffortLabel', (input, expected) => {
    expect(canonicalEffortToken(input)).toBe(expected);
    expect(shortEffortCaption(input)).toBe(expected);
    expect(modelEffortLabel(input)).toBe(expected);
    expect(effortHeadlineLabel(input)).toBe(expected);
    expect(effortBarLabel(input)).toBe(expected);
    expect(formatEffortDisplay(input)).toBe(expected);
    for (const zh of CHINESE_EFFORT_NAMES) {
      expect(shortEffortCaption(input)).not.toBe(zh);
      expect(modelEffortLabel(input)).not.toBe(zh);
    }
  });

  it('normalizes unset/empty effort defaults without leaking Chinese effort level names', () => {
    expect(shortEffortCaption(null)).toBe('');
    expect(shortEffortCaption(undefined)).toBe('');
    expect(shortEffortCaption('')).toBe('');
    expect(shortEffortCaption('native')).toBe('');
    expect(modelEffortLabel(null)).toBe('沿用原生');
    expect(modelEffortLabel('')).toBe('default');
    expect(effortHeadlineLabel(null)).toBe('default');
    expect(effortHeadlineLabel('')).toBe('default');
    expect(formatEffortDisplay('', '默认')).toBe('default');
  });

  it('ignores Chinese backend labels and derives canonical English tokens from value', () => {
    const backendChoices = [
      { value: 'auto', label: '自动' },
      { value: 'minimal', label: '最低' },
      { value: 'low', label: '低' },
      { value: 'medium', label: '中' },
      { value: 'med', label: '中' },
      { value: 'high', label: '高' },
      { value: 'xhigh', label: '很高' },
      { value: 'max', label: '最高' },
      { value: 'ultra', label: '极高' },
      { value: 'off', label: '关闭推理' },
      { value: 'none', label: '关' },
      { value: '', label: '默认' },
    ];
    for (const opt of backendChoices) {
      const expected = opt.value ? canonicalEffortToken(opt.value)! : 'default';
      expect(effortBarLabel(opt.value, opt.label)).toBe(expected);
      expect(formatEffortDisplay(opt.value, opt.label)).toBe(expected);
      expect(effortHeadlineLabel(opt.value, opt.label)).toBe(expected);
    }
  });

  it('builds English effort choices for unset defaults and OMP auto choices', () => {
    const unsetChoices = buildEffortChoices(
      [
        { value: 'low', label: '低' },
        { value: 'medium', label: '中' },
        { value: 'high', label: '高' },
        { value: 'max', label: '最高' },
      ],
      null,
      null,
    );
    expect(unsetChoices[0]).toMatchObject({ value: null, label: 'default', fullLabel: 'default', active: true });
    expect(unsetChoices.slice(1).map(item => item.label)).toEqual(['low', 'medium', 'high', 'max']);
    expect(unsetChoices.slice(1).map(item => item.fullLabel)).toEqual(['low', 'medium', 'high', 'max']);

    const ompChoices = buildEffortChoices(
      [
        { value: 'auto', label: '自动' },
        { value: 'low', label: 'low' },
        { value: 'medium', label: 'medium' },
        { value: 'high', label: 'high' },
      ],
      null,
      'auto',
    );
    expect(ompChoices.map(item => item.label)).toEqual(['auto', 'low', 'medium', 'high']);
    expect(ompChoices[0]).toMatchObject({ value: 'auto', label: 'auto', fullLabel: 'auto', active: true });
  });
});

describe('EffortSteppedSlider & EffortPopover effort tokens', () => {
  it('renders pure English tick labels even when raw step labels contain Chinese', () => {
    const { container } = render(
      <EffortSteppedSlider
        steps={[
          { value: null, label: '默认', shortLabel: '默认' },
          { value: 'auto', label: '自动', shortLabel: '自动' },
          { value: 'med', label: '中', shortLabel: '中' },
          { value: 'max', label: '最高', shortLabel: '最高' },
        ]}
        activeIndex={3}
        ariaLabel="思考深度"
        onSelect={vi.fn()}
      />,
    );
    expect(screen.getByRole('slider', { name: '思考深度' })).toHaveAttribute('aria-valuetext', 'max');
    const ticks = Array.from(container.querySelectorAll('.effort-slider-tick-btn')).map(el => el.textContent);
    expect(ticks).toEqual(['default', 'auto', 'medium', 'max']);
  });

  it('shows canonical English tokens in EffortPopover headline and slider for Codex max and OMP auto', () => {
    const api = new ApiClient('key');
    const codexCatalog = {
      value: {
        runtime: runtimeOption({ runtime: 'codex', display_name: 'Codex' }),
        items: [],
        default_model: 'gpt-5-codex',
        default_thinking: 'high',
        notices: [],
        thinking: {
          model: 'gpt-5-codex',
          current: 'high',
          selectable: true,
          options: [
            { value: 'none', label: 'none' },
            { value: 'minimal', label: 'minimal' },
            { value: 'low', label: 'low' },
            { value: 'medium', label: 'medium' },
            { value: 'high', label: 'high' },
            { value: 'xhigh', label: 'xhigh' },
            { value: 'max', label: '最高' },
          ],
        },
      },
      items: [],
      runtime: runtimeOption({ runtime: 'codex', display_name: 'Codex' }),
      loading: false,
      error: '',
      reload: vi.fn(),
    };

    const { rerender } = render(
      <EffortPopover
        api={api}
        projectId="p1"
        instance={{ ...instances[0], model: 'gpt-5-codex', reasoning_effort: 'max' }}
        catalog={codexCatalog}
        runtime={codexCatalog.runtime}
        connected={true}
        anchor={null}
        onClose={vi.fn()}
        onSaved={vi.fn()}
        onOpenModelPicker={vi.fn()}
        onFailure={vi.fn()}
      />,
    );

    expect(screen.getByTestId('effort-popover-headline')).toHaveTextContent('max');
    expect(screen.getByRole('slider', { name: '分析实例 思考深度' })).toHaveAttribute('aria-valuetext', 'max');
    const codexTicks = Array.from(document.querySelectorAll('.effort-slider-tick-btn')).map(el => el.textContent);
    expect(codexTicks).toEqual(['none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max']);

    rerender(
      <EffortPopover
        api={api}
        projectId="p1"
        instance={{ ...instances[0], runtime: 'omp', model: 'anthropic/claude', reasoning_effort: null }}
        catalog={{
          ...codexCatalog,
          value: {
            ...codexCatalog.value,
            default_thinking: null,
            thinking: {
              model: 'anthropic/claude',
              current: null,
              selectable: true,
              options: [
                { value: 'auto', label: '自动' },
                { value: 'low', label: '低' },
                { value: 'medium', label: '中' },
                { value: 'high', label: '高' },
              ],
            },
          },
        }}
        runtime={codexCatalog.runtime}
        connected={true}
        anchor={null}
        onClose={vi.fn()}
        onSaved={vi.fn()}
        onOpenModelPicker={vi.fn()}
        onFailure={vi.fn()}
      />,
    );

    expect(screen.getByTestId('effort-popover-headline')).toHaveTextContent('default');
    const ompTicks = Array.from(document.querySelectorAll('.effort-slider-tick-btn')).map(el => el.textContent);
    expect(ompTicks).toEqual(['default', 'auto', 'low', 'medium', 'high']);
  });

  it('splits 5-stage effortVisualTier cleanly (xhigh separate from high and peak) and renders luminous slider layers with zero inline styles', () => {
    expect(effortVisualTier('off')).toBe('off');
    expect(effortVisualTier('low')).toBe('low');
    expect(effortVisualTier('medium')).toBe('mid');
    expect(effortVisualTier('auto')).toBe('auto');
    expect(effortVisualTier('high')).toBe('high');
    expect(effortVisualTier('xhigh')).toBe('xhigh');
    expect(effortVisualTier('extra_high')).toBe('xhigh');
    expect(effortVisualTier('max')).toBe('peak');
    expect(effortVisualTier('ultra')).toBe('peak');
    expect(effortVisualTier('very_high')).toBe('peak');

    const steps = [
      { value: 'low', label: 'low' },
      { value: 'medium', label: 'medium' },
      { value: 'high', label: 'high' },
      { value: 'xhigh', label: 'xhigh' },
      { value: 'max', label: 'max' },
    ];
    const { container, rerender } = render(
      <EffortSteppedSlider steps={steps} activeIndex={3} ariaLabel="思考深度" onSelect={vi.fn()}/>,
    );
    expect(screen.getByRole('slider', { name: '思考深度' })).toHaveAttribute('data-tier', 'xhigh');
    expect(container.querySelector('.effort-slider-shimmer')).not.toBeNull();
    expect(container.querySelector('.effort-slider-thumb-core')).not.toBeNull();
    expect(container.querySelectorAll('[style]').length).toBe(0);

    rerender(<EffortSteppedSlider steps={steps} activeIndex={4} ariaLabel="思考深度" onSelect={vi.fn()}/>);
    expect(screen.getByRole('slider', { name: '思考深度' })).toHaveAttribute('data-tier', 'peak');
    expect(container.querySelectorAll('linearGradient stop.effort-slider-stop-3').length).toBe(2);
    expect(container.querySelectorAll('[style]').length).toBe(0);
  });

  it('derives channel model effort options and runtime controls for claude and codex custom/channel models', () => {
    const disabledModel = { id: 'fast-mini', label: null, origin: 'remote' as const, observed_at: null, reasoning_disabled: true };
    expect(channelModelEffortOptions(disabledModel)).toEqual({
      model: 'fast-mini',
      current: null,
      options: [],
      selectable: false,
    });
    expect(computeEffortAvailability({
      catalogValue: null,
      catalogItems: [],
      catalogLoading: false,
      catalogError: null,
      runtime: runtimeOption({ runtime: 'claude', display_name: 'Claude Code', reasoning_efforts: ['low', 'high'] }),
      recordedSource: { key: 'channel:ch-1:1', label: 'Proxy', evidence: 'configured', channelId: 'ch-1' },
      currentModel: 'fast-mini',
      resolvedNativeDefault: null,
      model: 'fast-mini',
      channelModel: disabledModel,
    })).toEqual({ kind: 'unsupported', text: '当前模型不支持调节思考深度' });
    expect(controlsForModel(null, [], 'fast-mini', null, 'fast-mini', disabledModel, 'claude')).toBeUndefined();

    const customClaudeModel = {
      id: 'deepseek-r1',
      label: 'DeepSeek R1',
      origin: 'remote' as const,
      observed_at: null,
      reasoning_efforts: ['low', 'high'],
      custom_efforts: ['low', 'medium', 'xhigh', 'max'],
      default_effort: 'xhigh',
      fast_offered: true,
    };
    const channelOpts = channelModelEffortOptions(customClaudeModel);
    expect(channelOpts?.options.map(item => item.value)).toEqual(['low', 'medium', 'xhigh', 'max']);
    expect(channelOpts?.current).toBe('xhigh');
    expect(effortOptionsForModel(null, [], undefined, 'deepseek-r1', null, 'deepseek-r1', customClaudeModel).map(o => o.value))
      .toEqual(['low', 'medium', 'xhigh', 'max']);
    expect(controlsForModel(null, [], 'deepseek-r1', null, 'deepseek-r1', customClaudeModel, 'claude')).toMatchObject({
      ultracode_supported: true,
      fast_mode_supported: true,
    });

    const codexFastChannel = {
      id: 'gpt-5.4-custom',
      label: null,
      origin: 'remote' as const,
      observed_at: null,
      fast_offered: true,
    };
    const codexControls = controlsForModel(null, [], 'gpt-5.4-custom', null, 'gpt-5.4-custom', codexFastChannel, 'codex');
    expect(codexControls?.service_tiers?.map(t => t.value)).toEqual(['default', 'priority']);
  });
});
