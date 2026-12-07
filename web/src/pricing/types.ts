export type UsagePriceKey = { instance_id: string; runtime: string; model_id: string; channel_id: string | null };
export type UsageTokenPrices = {
  input_usd_per_million: string; output_usd_per_million: string;
  cache_read_usd_per_million: string; cache_write_usd_per_million: string;
};
export type UserUsagePrice = { key: UsagePriceKey; prices: UsageTokenPrices };
export type UsageReservationPolicy = {
  default_usd: string;
  instances: { instance_id: string; amount_usd: string }[];
  rules: { rule_ref: { rule_id: string; version: string }; amount_usd: string }[];
};
export type UsagePricing = { prices: UserUsagePrice[]; reservations: UsageReservationPolicy };
export type UsagePricingView = { version: string; configuration: UsagePricing };
export type UsagePricingWrite = { command_id: string; expected_version: string; configuration: UsagePricing };

/** These versions are the frozen Rust DTO's u64 numbers, not the editable view's decimal-string version. */
export type FrozenUsagePrice = { source: 'user'; pricing_version: number; key: UsagePriceKey; prices: UsageTokenPrices };
export type FrozenRunUsagePrice = {
  task_id: string; run_id: string; instance_id: string; runtime: string | null; model_id: string | null;
  channel_id: string | null; pricing_version: number; price_ref: FrozenUsagePrice | null;
};
export type CostReservation = {
  turn_id: string; instance_id: string; runtime: string | null; model_id: string | null; channel_id: string | null;
  pricing_version: number; amount_usd: string; state: 'held' | 'settled' | 'released'; price_ref: FrozenUsagePrice | null;
  rule_ref?: { rule_id: string; version: string } | null; settlement_source?: 'native' | 'estimated' | 'unknown' | null;
  release_reason?: 'not_written' | 'native_refused' | null; model_mismatch?: boolean;
};

export const PRICE_FIELDS: { key: keyof UsageTokenPrices; label: string }[] = [
  { key: 'input_usd_per_million', label: '输入' }, { key: 'output_usd_per_million', label: '输出' },
  { key: 'cache_read_usd_per_million', label: '缓存读取' }, { key: 'cache_write_usd_per_million', label: '缓存写入' },
];
export const priceKey = (key: UsagePriceKey) => JSON.stringify([key.instance_id, key.runtime, key.model_id, key.channel_id]);
