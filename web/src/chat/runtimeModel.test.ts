import { describe, expect, it } from 'vitest';
import { runtimeOption } from '../test/chatFixtures';
import { displayInstanceModel, effectiveInstanceModel, modelDefault, modelTerm, runtimeAllowsModel } from './runtimeModel';

describe('model selection routes', () => {
  it('distinguishes Amp routing modes and bridge defaults from a native model ID', () => {
    expect(modelTerm('amp')).toBe('运行档位'); expect(modelDefault('amp')).toBe('桥接默认档位');
    expect(modelTerm('codex')).toBe('模型'); expect(modelDefault(undefined)).toBe('默认模型');
    expect(modelDefault('codex', 'gpt-5.4')).toBe('gpt-5.4');
    expect(modelDefault('amp', 'high')).toBe('high');
    expect(effectiveInstanceModel({ model: 'opus', configured_model: 'sonnet' }, 'haiku')).toBe('opus');
    expect(effectiveInstanceModel({ model: null, configured_model: 'sonnet' }, 'haiku')).toBe('haiku');
    expect(effectiveInstanceModel({ model: null, configured_model: 'sonnet' })).toBe('sonnet');
    expect(displayInstanceModel({ runtime: 'codex', model: null, configured_model: 'gpt-5.4' })).toBe('gpt-5.4');
    expect(displayInstanceModel({ runtime: 'codex', model: null, configured_model: null })).toBe('默认模型');
    expect(displayInstanceModel({ runtime: 'amp', model: null, configured_model: null })).toBe('桥接默认档位');
  });
  it('keeps older-service behavior and requires an explicit route for protocol models', () => {
    const runtime = runtimeOption({ runtime: 'opencode', display_name: 'OpenCode' });
    expect(runtimeAllowsModel(undefined)).toBe(false);
    expect(runtimeAllowsModel(undefined, true)).toBe(true);
    expect(runtimeAllowsModel({ ...runtime, model_arguments: true })).toBe(true);
    expect(runtimeAllowsModel({ ...runtime, model_arguments: false })).toBe(false);
    expect(runtimeAllowsModel({ ...runtime, model_arguments: false, model_selection: 'none' })).toBe(false);
    expect(runtimeAllowsModel({ ...runtime, model_arguments: true, model_selection: 'none' })).toBe(false);
    expect(runtimeAllowsModel({ ...runtime, model_arguments: true, model_selection: 'arguments' })).toBe(true);
    expect(runtimeAllowsModel({ ...runtime, model_arguments: false, model_selection: 'session_config' })).toBe(true);
  });
});
