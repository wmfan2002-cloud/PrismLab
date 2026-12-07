import claude from '@lobehub/icons-static-svg/icons/claude-color.svg?url&no-inline';
import openai from '@lobehub/icons-static-svg/icons/openai.svg?url&no-inline';
import opencode from '@lobehub/icons-static-svg/icons/opencode.svg?url&no-inline';
import pi from '@lobehub/icons-static-svg/icons/pi.svg?url&no-inline';
import omp from '../assets/agents/omp.svg?url&no-inline';
import gemini from '@lobehub/icons-static-svg/icons/geminicli-color.svg?url&no-inline';
import antigravity from '@lobehub/icons-static-svg/icons/antigravity-color.svg?url&no-inline';
import hermes from '@lobehub/icons-static-svg/icons/hermesagent.svg?url&no-inline';
import kimi from '@lobehub/icons-static-svg/icons/kimi-color.svg?url&no-inline';
import grok from '@lobehub/icons-static-svg/icons/grok.svg?url&no-inline';
import codebuddy from '@lobehub/icons-static-svg/icons/codebuddy-color.svg?url&no-inline';
import qwen from '@lobehub/icons-static-svg/icons/qwen-color.svg?url&no-inline';
import copilot from '@lobehub/icons-static-svg/icons/copilot-color.svg?url&no-inline';
import mimo from '@lobehub/icons-static-svg/icons/xiaomimimo.svg?url&no-inline';
import cline from '@lobehub/icons-static-svg/icons/cline.svg?url&no-inline';
import cursor from '@lobehub/icons-static-svg/icons/cursor.svg?url&no-inline';
import devin from '@lobehub/icons-static-svg/icons/devin-color.svg?url&no-inline';
import junie from '@lobehub/icons-static-svg/icons/junie-color.svg?url&no-inline';
import kilocode from '@lobehub/icons-static-svg/icons/kilocode.svg?url&no-inline';
import kiro from '@lobehub/icons-static-svg/icons/kiro-color.svg?url&no-inline';
import mistral from '@lobehub/icons-static-svg/icons/mistral-color.svg?url&no-inline';
import qoder from '@lobehub/icons-static-svg/icons/qoder-color.svg?url&no-inline';
import deepseek from '@lobehub/icons-static-svg/icons/deepseek-color.svg?url&no-inline';
import goose from '@lobehub/icons-static-svg/icons/goose.svg?url&no-inline';
import amp from '@lobehub/icons-static-svg/icons/amp-color.svg?url&no-inline';
import minimax from '@lobehub/icons-static-svg/icons/minimax-color.svg?url&no-inline';
import poolside from '@lobehub/icons-static-svg/icons/poolside-color.svg?url&no-inline';
import commandcode from '@lobehub/icons-static-svg/icons/commandcode.svg?url&no-inline';
import zhipu from '@lobehub/icons-static-svg/icons/zhipu-color.svg?url&no-inline';
import stepfun from '@lobehub/icons-static-svg/icons/stepfun-color.svg?url&no-inline';
import factory from '../assets/agents/factory.svg?url&no-inline';
import dimcode from '../assets/agents/dim-color.svg?url&no-inline';
import roocode from '@lobehub/icons-static-svg/icons/roocode.svg?url&no-inline';
import trae from '@lobehub/icons-static-svg/icons/trae-color.svg?url&no-inline';
import windsurf from '@lobehub/icons-static-svg/icons/windsurf.svg?url&no-inline';
import zed from '../assets/agents/zed.svg?url&no-inline';
import snow from '../assets/agents/snow.png?url&no-inline';
import volcengine from '@lobehub/icons-static-svg/icons/volcengine-color.svg?url&no-inline';

/** The catalogue identifies runtimes, not models or roles. Logos are local MIT-licensed LobeHub / Magpie SVGs. */
const BRANDS: Record<string, { name: string; asset: string; monochrome: boolean; source?: string }> = {
  claude: { name: 'Claude', asset: claude, monochrome: false },
  codex: { name: 'OpenAI · Codex', asset: openai, monochrome: true },
  opencode: { name: 'OpenCode', asset: opencode, monochrome: true },
  pi: { name: 'Pi Agent', asset: pi, monochrome: true },
  omp: { name: 'OMP (oh-my-pi)', asset: omp, monochrome: true, source: 'Magpie · MIT' },
  gemini: { name: 'Gemini CLI', asset: gemini, monochrome: false },
  antigravity: { name: 'Antigravity', asset: antigravity, monochrome: false },
  hermes: { name: 'Hermes Agent', asset: hermes, monochrome: true },
  kimi: { name: 'Kimi', asset: kimi, monochrome: false },
  'grok-build': { name: 'Grok', asset: grok, monochrome: true },
  codebuddy: { name: 'CodeBuddy', asset: codebuddy, monochrome: false },
  qwen: { name: 'Qwen Code', asset: qwen, monochrome: false },
  copilot: { name: 'GitHub Copilot', asset: copilot, monochrome: false },
  mimocode: { name: 'MiMo Code', asset: mimo, monochrome: true },
  cline: { name: 'Cline', asset: cline, monochrome: true },
  cursor: { name: 'Cursor', asset: cursor, monochrome: true },
  devin: { name: 'Devin', asset: devin, monochrome: false },
  junie: { name: 'Junie', asset: junie, monochrome: false },
  kilocode: { name: 'Kilo Code', asset: kilocode, monochrome: true },
  kiro: { name: 'Kiro CLI', asset: kiro, monochrome: false },
  mistral: { name: 'Mistral Vibe', asset: mistral, monochrome: false },
  qoder: { name: 'Qoder CLI', asset: qoder, monochrome: false },
  dsh: { name: 'DeepSeek Harness', asset: deepseek, monochrome: false },
  goose: { name: 'Goose', asset: goose, monochrome: true },
  amp: { name: 'Amp', asset: amp, monochrome: false },
  'minimax-code': { name: 'MiniMax Code', asset: minimax, monochrome: false },
  poolside: { name: 'Poolside', asset: poolside, monochrome: false },
  commandcode: { name: 'Command Code', asset: commandcode, monochrome: true },
  'glm-acp-agent': { name: 'GLM ACP Agent', asset: zhipu, monochrome: false },
  stepcode: { name: 'Step Code', asset: stepfun, monochrome: false },
  droid: { name: 'Droid', asset: factory, monochrome: true, source: 'Magpie · MIT' },
  dimcode: { name: 'DimCode', asset: dimcode, monochrome: false, source: 'Magpie · MIT' },
  roocode: { name: 'Roo Code', asset: roocode, monochrome: true },
  trae: { name: 'TRAE', asset: trae, monochrome: false },
  windsurf: { name: 'Windsurf', asset: windsurf, monochrome: true },
  zed: { name: 'Zed', asset: zed, monochrome: true, source: 'Magpie · MIT' },
  snow: { name: 'Snow CLI', asset: snow, monochrome: false, source: 'Magpie · MIT' },
  volcengine: { name: 'Volcengine', asset: volcengine, monochrome: false },
};
const ALIASES: Record<string, string> = {
  'claude-code': 'claude',
  'pi-rpc': 'pi',
  'oh-my-pi': 'omp',
  openai: 'codex',
  'gemini-cli': 'gemini',
  grok: 'grok-build',
  deepseek: 'dsh',
  'kimi-code': 'kimi',
  glm: 'glm-acp-agent',
  zhipu: 'glm-acp-agent',
  minimax: 'minimax-code',
  mcode: 'minimax-code',
  factory: 'droid',
  'factory-droid': 'droid',
  dim: 'dimcode',
  roo: 'roocode',
  mimo: 'mimocode',
  'mimo-code': 'mimocode',
  step: 'stepcode',
  'step-code': 'stepcode',
  'command-code': 'commandcode',
  cmdc: 'commandcode',
  vibe: 'mistral',
  'mistral-vibe': 'mistral',
  'vibe-acp': 'mistral',
  kilo: 'kilocode',
  'snow-cli': 'snow',
  doubao: 'volcengine',
  ark: 'volcengine',
};

export function agentBrand(runtime?: string) {
  const key = runtime?.trim().toLocaleLowerCase() ?? '';
  const resolved = ALIASES[key] ?? key;
  const brand = BRANDS[resolved];
  return {
    key: resolved,
    name: brand?.name ?? runtime ?? 'Agent',
    asset: brand?.asset,
    monochrome: brand?.monochrome ?? false,
    initial: runtime?.trim().slice(0, 1).toLocaleUpperCase() || 'A',
    source: brand ? (brand.source ?? 'LobeHub · MIT') : '运行时名称首字母',
  };
}

/** Runtime recognition only: it never assigns a role or implies availability. */
export default function AgentAvatar({ runtime, className = '' }: { runtime?: string; className?: string }) {
  const brand = agentBrand(runtime);
  return <span className={`agent-avatar agent-avatar-${brand.key || 'unknown'} ${className}`.trim()} aria-hidden="true" title={brand.name} data-logo-source={brand.source} data-runtime={brand.key}>
    {brand.asset ? <img className="agent-brand-mark" src={brand.asset} alt="" draggable={false} data-monochrome={brand.monochrome ? 'true' : undefined}/> : <span className="agent-brand-fallback">{brand.initial}</span>}
  </span>;
}
