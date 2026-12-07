export type ServiceConcurrencyLimits = {
  max_live_processes: number | null;
  instance_limits: { project_id: string; instance_id: string; max_concurrent: number }[];
  runtime_limits: Record<string, number>;
};
export type ServiceConcurrencySnapshot = {
  version: string;
  usage: { limits: ServiceConcurrencyLimits; live_processes: number; working_sessions: number;
    instances: { project_id: string; instance_id: string; working_sessions: number; limit: number | null }[];
    runtimes: Record<string, number>;
  };
};
