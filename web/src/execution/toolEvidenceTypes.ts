/** Native-listed commands, not enabled-state evidence or proof that a skill body was read or executed. */
export type NativeSkillsReport = {
  source: 'pi_get_commands'; coverage: 'command_catalog'; observed_at_ms: number | null;
} & (
  | { status: 'reported'; entries: { name: string; scope: 'user' | 'project' | 'temporary' | null; origin: 'package' | 'top-level' | null }[]; truncated: boolean }
  | { status: 'failed'; reason: 'request_failed' | 'invalid_response' | 'timeout' | 'transport_unavailable' | 'process_exited' }
);

/** Observations belonging to one native launch attempt, never a merged runtime inventory. */
export type ToolEvidenceAttempt = {
  attempt_id: string; session_id: string; runtime: string; runtime_version: string; resumed: boolean;
  projection: {
    source: 'lab_launch';
    lab_bridge: 'configured' | 'disabled' | null;
    external_mcp: 'inherited' | 'inherited_plus_pinned' | 'disabled' | null;
    skills: 'inherited' | 'inherited_plus_pinned' | 'disabled' | null;
    observed_at_ms: number | null;
  } | null;
  mcp: {
    source: 'codex_startup_status'; coverage: 'reported_only';
    servers: { name: string; status: 'starting' | 'ready' | 'failed' | 'cancelled'; observed_at_ms: number | null }[];
  } | null;
  skills: NativeSkillsReport | null;
  lab_bridge_first_call: { tool: string; turn_id: string; observed_at_ms: number | null } | null;
  background?: import('../processes/backgroundTypes').NativeBackgroundEvidence | null;
  pinned?: { frozen: import('../customization/types').FrozenToolSet; observed_at_ms: number | null; report: { capture_id: string; skill_catalog: 'not_requested' | 'pending' | 'discovered' | 'failed' | 'partial' | 'timeout'; discovered_skills: string[]; input_written_turns: string[]; input_written_turns_truncated?: boolean; mcp_servers: string[]; full_skill_content_loaded: boolean | null } | null } | null;
};

export type RunToolEvidence = { attempts: ToolEvidenceAttempt[] };
