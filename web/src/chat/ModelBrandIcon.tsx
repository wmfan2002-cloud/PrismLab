import type { JSX } from 'react';
import { Sparkles } from 'lucide-react';
import claude from '@lobehub/icons-static-svg/icons/claude-color.svg?url&no-inline';
import openai from '@lobehub/icons-static-svg/icons/openai.svg?url&no-inline';
import gemini from '@lobehub/icons-static-svg/icons/gemini-color.svg?url&no-inline';
import deepseek from '@lobehub/icons-static-svg/icons/deepseek-color.svg?url&no-inline';
import qwen from '@lobehub/icons-static-svg/icons/qwen-color.svg?url&no-inline';
import kimi from '@lobehub/icons-static-svg/icons/kimi-color.svg?url&no-inline';
import zhipu from '@lobehub/icons-static-svg/icons/zhipu-color.svg?url&no-inline';
import minimax from '@lobehub/icons-static-svg/icons/minimax-color.svg?url&no-inline';
import grok from '@lobehub/icons-static-svg/icons/grok.svg?url&no-inline';
import mistral from '@lobehub/icons-static-svg/icons/mistral-color.svg?url&no-inline';
import stepfun from '@lobehub/icons-static-svg/icons/stepfun-color.svg?url&no-inline';
import doubao from '@lobehub/icons-static-svg/icons/doubao-color.svg?url&no-inline';
import xiaomimimo from '@lobehub/icons-static-svg/icons/xiaomimimo.svg?url&no-inline';
import meta from '@lobehub/icons-static-svg/icons/meta-color.svg?url&no-inline';
import hunyuan from '@lobehub/icons-static-svg/icons/hunyuan-color.svg?url&no-inline';
import wenxin from '@lobehub/icons-static-svg/icons/wenxin-color.svg?url&no-inline';
import cohere from '@lobehub/icons-static-svg/icons/cohere-color.svg?url&no-inline';
import perplexity from '@lobehub/icons-static-svg/icons/perplexity-color.svg?url&no-inline';

export type ModelBrandMatch = {
  id: string;
  label: string;
  asset: string;
  monochrome: boolean;
};

type ModelBrandRule = ModelBrandMatch & {
  pattern: RegExp;
};

const MODEL_BRAND_RULES: readonly ModelBrandRule[] = [
  {
    id: 'claude',
    label: 'Claude',
    asset: claude,
    monochrome: false,
    pattern: /(?:claude|sonnet|opus|haiku|anthropic)/,
  },
  {
    id: 'openai',
    label: 'OpenAI',
    asset: openai,
    monochrome: true,
    pattern: /(?:gpt|chatgpt|openai|codex|(?:^|[/:\s._-])o[134](?:$|[-_./:\s])|(?:^|[/:\s._-])astra(?:$|[-_./:\s0-9])|(?:^|[/:\s._-])sol(?:$|[-_./:\s0-9]))/,
  },
  {
    id: 'gemini',
    label: 'Gemini',
    asset: gemini,
    monochrome: false,
    pattern: /(?:gemini|gemma|imagen|antigravity|(?:^|[/:\s._-])veo(?:$|[-_./:\s0-9]))/,
  },
  {
    id: 'deepseek',
    label: 'DeepSeek',
    asset: deepseek,
    monochrome: false,
    pattern: /deepseek/,
  },
  {
    id: 'qwen',
    label: 'Qwen',
    asset: qwen,
    monochrome: false,
    pattern: /(?:qwen|qwq|qvq|tongyi)/,
  },
  {
    id: 'kimi',
    label: 'Kimi',
    asset: kimi,
    monochrome: false,
    pattern: /(?:kimi|moonshot)/,
  },
  {
    id: 'zhipu',
    label: 'Zhipu',
    asset: zhipu,
    monochrome: false,
    pattern: /(?:chatglm|zhipu|(?:^|[/:\s._-])glm(?:$|[-_./:\s0-9])|(?:^|[/:\s._-])z\.ai(?:$|[/:\s._-]))/,
  },
  {
    id: 'minimax',
    label: 'MiniMax',
    asset: minimax,
    monochrome: false,
    pattern: /(?:minimax|abab)/,
  },
  {
    id: 'grok',
    label: 'Grok',
    asset: grok,
    monochrome: true,
    pattern: /(?:grok|(?:^|[/:\s._-])xai(?:$|[-_./:\s0-9]))/,
  },
  {
    id: 'mistral',
    label: 'Mistral',
    asset: mistral,
    monochrome: false,
    pattern: /(?:mistral|codestral|devstral|pixtral|mixtral|ministral)/,
  },
  {
    id: 'stepfun',
    label: 'StepFun',
    asset: stepfun,
    monochrome: false,
    pattern: /(?:stepfun|(?:^|[/:\s._-])step(?:[-_./]|[123]))/,
  },
  {
    id: 'doubao',
    label: 'Doubao',
    asset: doubao,
    monochrome: false,
    pattern: /(?:doubao|volcengine|(?:^|[/:\s._-])seed-)/,
  },
  {
    id: 'mimo',
    label: 'MiMo',
    asset: xiaomimimo,
    monochrome: true,
    pattern: /(?:xiaomimimo|(?:^|[/:\s._-])mimo(?:$|[-_./:\s0-9]))/,
  },
  {
    id: 'meta',
    label: 'Meta',
    asset: meta,
    monochrome: false,
    pattern: /llama/,
  },
  {
    id: 'hunyuan',
    label: 'Hunyuan',
    asset: hunyuan,
    monochrome: false,
    pattern: /hunyuan/,
  },
  {
    id: 'wenxin',
    label: 'Wenxin',
    asset: wenxin,
    monochrome: false,
    pattern: /(?:ernie|wenxin)/,
  },
  {
    id: 'cohere',
    label: 'Cohere',
    asset: cohere,
    monochrome: false,
    pattern: /(?:cohere|command-[ra](?:$|[-_./:\s0-9]))/,
  },
  {
    id: 'perplexity',
    label: 'Perplexity',
    asset: perplexity,
    monochrome: false,
    pattern: /(?:perplexity|(?:^|[/:\s._-])sonar(?:$|[-_./:\s0-9]))/,
  },
];

function matchBrandText(text: string): ModelBrandMatch | null {
  for (const rule of MODEL_BRAND_RULES) {
    if (rule.pattern.test(text)) {
      return {
        id: rule.id,
        label: rule.label,
        asset: rule.asset,
        monochrome: rule.monochrome,
      };
    }
  }
  return null;
}

export function resolveModelBrand(model?: string | null): ModelBrandMatch | null {
  const normalized = model?.trim().toLocaleLowerCase();
  if (!normalized) return null;
  const slashIndex = normalized.lastIndexOf('/');
  if (slashIndex >= 0 && slashIndex < normalized.length - 1) {
    const tailMatch = matchBrandText(normalized.slice(slashIndex + 1));
    if (tailMatch) return tailMatch;
  }
  return matchBrandText(normalized);
}

function snapSizeBucket(size: number): '12' | '14' | '15' | '16' {
  if (size <= 12) return '12';
  if (size <= 14) return '14';
  if (size <= 15) return '15';
  return '16';
}

export default function ModelBrandIcon({
  model,
  size,
  className = '',
  fallback = 'sparkles',
}: {
  model?: string | null;
  size?: number;
  className?: string;
  fallback?: 'sparkles' | 'none';
}): JSX.Element | null {
  const resolvedSize = size ?? 14;
  const sizeBucket = snapSizeBucket(resolvedSize);
  const brand = resolveModelBrand(model);

  if (!brand) {
    if (fallback === 'none') return null;
    return (
      <span
        className={`model-brand-icon model-brand-icon-fallback ${className}`.trim()}
        data-size={sizeBucket}
        aria-hidden="true"
      >
        <Sparkles
          size={resolvedSize}
          strokeWidth={1.75}
          className="model-brand-fallback-icon"
          aria-hidden="true"
        />
      </span>
    );
  }

  return (
    <span
      className={`model-brand-icon ${className}`.trim()}
      data-brand={brand.id}
      data-size={sizeBucket}
      aria-hidden="true"
    >
      <img
        className="model-brand-mark"
        src={brand.asset}
        alt=""
        draggable={false}
        data-monochrome={brand.monochrome ? 'true' : undefined}
      />
    </span>
  );
}
