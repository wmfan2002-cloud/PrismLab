import { render } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import AgentAvatar, { agentBrand } from './AgentAvatar';

const COLOR_RUNTIMES: Array<[string, string, string, string]> = [
  ['claude', 'claude-color', 'Claude', 'LobeHub · MIT'],
  ['gemini', 'geminicli-color', 'Gemini CLI', 'LobeHub · MIT'],
  ['antigravity', 'antigravity-color', 'Antigravity', 'LobeHub · MIT'],
  ['kimi', 'kimi-color', 'Kimi', 'LobeHub · MIT'],
  ['codebuddy', 'codebuddy-color', 'CodeBuddy', 'LobeHub · MIT'],
  ['qwen', 'qwen-color', 'Qwen Code', 'LobeHub · MIT'],
  ['copilot', 'copilot-color', 'GitHub Copilot', 'LobeHub · MIT'],
  ['devin', 'devin-color', 'Devin', 'LobeHub · MIT'],
  ['junie', 'junie-color', 'Junie', 'LobeHub · MIT'],
  ['kiro', 'kiro-color', 'Kiro CLI', 'LobeHub · MIT'],
  ['mistral', 'mistral-color', 'Mistral Vibe', 'LobeHub · MIT'],
  ['qoder', 'qoder-color', 'Qoder CLI', 'LobeHub · MIT'],
  ['dsh', 'deepseek-color', 'DeepSeek Harness', 'LobeHub · MIT'],
  ['amp', 'amp-color', 'Amp', 'LobeHub · MIT'],
  ['minimax-code', 'minimax-color', 'MiniMax Code', 'LobeHub · MIT'],
  ['poolside', 'poolside-color', 'Poolside', 'LobeHub · MIT'],
  ['glm-acp-agent', 'zhipu-color', 'GLM ACP Agent', 'LobeHub · MIT'],
  ['stepcode', 'stepfun-color', 'Step Code', 'LobeHub · MIT'],
  ['dimcode', 'dim-color', 'DimCode', 'Magpie · MIT'],
  ['trae', 'trae-color', 'TRAE', 'LobeHub · MIT'],
];

const MONOCHROME_RUNTIMES: Array<[string, string, string, string]> = [
  ['codex', 'openai', 'OpenAI · Codex', 'LobeHub · MIT'],
  ['opencode', 'opencode', 'OpenCode', 'LobeHub · MIT'],
  ['pi', 'pi', 'Pi Agent', 'LobeHub · MIT'],
  ['omp', 'omp', 'OMP (oh-my-pi)', 'Magpie · MIT'],
  ['hermes', 'hermesagent', 'Hermes Agent', 'LobeHub · MIT'],
  ['grok-build', 'grok', 'Grok', 'LobeHub · MIT'],
  ['mimocode', 'xiaomimimo', 'MiMo Code', 'LobeHub · MIT'],
  ['cline', 'cline', 'Cline', 'LobeHub · MIT'],
  ['cursor', 'cursor', 'Cursor', 'LobeHub · MIT'],
  ['kilocode', 'kilocode', 'Kilo Code', 'LobeHub · MIT'],
  ['goose', 'goose', 'Goose', 'LobeHub · MIT'],
  ['commandcode', 'commandcode', 'Command Code', 'LobeHub · MIT'],
  ['droid', 'factory', 'Droid', 'Magpie · MIT'],
  ['roocode', 'roocode', 'Roo Code', 'LobeHub · MIT'],
  ['windsurf', 'windsurf', 'Windsurf', 'LobeHub · MIT'],
  ['zed', 'zed', 'Zed', 'Magpie · MIT'],
];

describe('runtime brand identity', () => {
  it.each(COLOR_RUNTIMES)('renders a full-color brand asset without monochrome inversion for %s', (runtime, asset, name, source) => {
    const { container } = render(<AgentAvatar runtime={runtime}/>);
    const icon = container.firstElementChild!;
    const img = icon.querySelector('img.agent-brand-mark');
    expect(icon).toHaveAttribute('aria-hidden', 'true');
    expect(icon).toHaveAttribute('data-runtime', runtime);
    expect(icon).toHaveAttribute('data-logo-source', source);
    expect(icon).toHaveAttribute('title', name);
    expect(img).not.toBeNull();
    expect(img).toHaveAttribute('alt', '');
    expect(img).not.toHaveAttribute('data-monochrome');
    expect(container.querySelector('[style]')).toBeNull();
    expect(img?.getAttribute('src')).toContain(`/${asset}.svg`);
    expect(img?.getAttribute('src')).not.toMatch(/^(?:https?:|data:|\/\/)/);
    expect(agentBrand(runtime)).toMatchObject({ key: runtime, name, monochrome: false, source });
    expect(agentBrand(runtime).asset).not.toMatch(/^https?:/);
    expect(agentBrand(` ${runtime.toUpperCase()} `)).toMatchObject({ key: runtime, name, monochrome: false, asset: agentBrand(runtime).asset });
  });

  it.each(MONOCHROME_RUNTIMES)('marks the monochrome %s runtime asset for dark-mode inversion', (runtime, asset, name, source) => {
    const { container } = render(<AgentAvatar runtime={runtime}/>);
    const icon = container.firstElementChild!;
    const img = icon.querySelector('img.agent-brand-mark');
    expect(icon).toHaveAttribute('aria-hidden', 'true');
    expect(icon).toHaveAttribute('data-runtime', runtime);
    expect(icon).toHaveAttribute('data-logo-source', source);
    expect(icon).toHaveAttribute('title', name);
    expect(img).not.toBeNull();
    expect(img).toHaveAttribute('alt', '');
    expect(img).toHaveAttribute('data-monochrome', 'true');
    expect(container.querySelector('[style]')).toBeNull();
    expect(img?.getAttribute('src')).toContain(`/${asset}.svg`);
    expect(img?.getAttribute('src')).not.toMatch(/^(?:https?:|data:|\/\/)/);
    expect(agentBrand(runtime)).toMatchObject({ key: runtime, name, monochrome: true, source });
    expect(agentBrand(` ${runtime.toUpperCase()} `)).toMatchObject({ key: runtime, name, monochrome: true, asset: agentBrand(runtime).asset });
  });

  it('gives omp a dedicated crisp SVG brand mark instead of a letter fallback', () => {
    const { container } = render(<AgentAvatar runtime="omp"/>);
    const img = container.querySelector('img.agent-brand-mark');
    expect(img).not.toBeNull();
    expect(img?.getAttribute('src')).toContain('/omp.svg');
    expect(img).toHaveAttribute('data-monochrome', 'true');
    expect(container.querySelector('.agent-brand-fallback')).toBeNull();
    expect(agentBrand('oh-my-pi').asset).toBe(agentBrand('omp').asset);
  });

  it('uses an explicit initial for absent or unknown identities, without borrowing an unrelated provider logo', () => {
    for (const runtime of ['auggie', 'bob', 'cortex-code', 'deepagents', 'zcode', 'custom-agent', 'DeepSeek V3']) {
      expect(agentBrand(runtime)).toMatchObject({ asset: undefined, monochrome: false, initial: runtime[0].toUpperCase(), source: '运行时名称首字母' });
    }
    const { container, rerender } = render(<AgentAvatar runtime="custom-agent" className="inline"/>);
    expect(container.firstElementChild).toHaveClass('inline');
    expect(container).toHaveTextContent('C');
    rerender(<AgentAvatar/>);
    expect(container).toHaveTextContent('A');
    expect(agentBrand('pi-rpc').asset).toBe(agentBrand('pi').asset);
    expect(agentBrand('OpenAI').asset).toBe(agentBrand('codex').asset);
    expect(agentBrand('glm').asset).toBe(agentBrand('glm-acp-agent').asset);
    expect(agentBrand('zhipu').asset).toBe(agentBrand('glm-acp-agent').asset);
    expect(agentBrand('deepseek').asset).toBe(agentBrand('dsh').asset);
    expect(agentBrand('factory').asset).toBe(agentBrand('droid').asset);
    expect(agentBrand('roo').asset).toBe(agentBrand('roocode').asset);
    expect(agentBrand('dim').asset).toBe(agentBrand('dimcode').asset);
  });
});
