import type { ProjectSnapshot } from './types';

/** A zero limit means the user has left conversation turns unrestricted. */
export function turnsExhausted(usage: ProjectSnapshot['authorization']) {
  return usage.max_turns > 0 && usage.used_turns >= usage.max_turns;
}

export function turnUsage(usage: ProjectSnapshot['authorization']) {
  return usage.max_turns > 0 ? `${usage.used_turns} / ${usage.max_turns} 轮` : `${usage.used_turns} 轮 · 不限轮次`;
}
