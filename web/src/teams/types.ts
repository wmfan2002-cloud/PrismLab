// DTOs of /api/v1/agent-config/team-presets and /api/v1/projects/{project}/team/*.
// Aligned with crates/prismlab-web/src/team_presets.rs.

export type TeamPresetControlMode = 'automatic' | 'fine';
export type TeamPresetAssemblyMode = 'selected' | 'all_installed';

export type TeamPresetMember = {
  enabled: boolean;
  default_model?: string | null;
  role_description?: string | null;
};

export type TeamPreset = {
  id: string;
  name: string;
  description: string | null;
  coordinator_runtime?: string | null;
  coordinator_model?: string | null;
  control_mode?: TeamPresetControlMode | null;
  parallel_limit?: number | null;
  mode?: TeamPresetAssemblyMode;
  /** Members keyed by runtime identifier (e.g. "claude", "codex", "pi"). */
  members: Record<string, TeamPresetMember>;
  created_at_ms?: number;
  updated_at_ms?: number;
  created_at: string;
  updated_at: string;
};

export type TeamPresetInput = {
  name: string;
  description?: string | null;
  coordinator_runtime?: string | null;
  coordinator_model?: string | null;
  control_mode?: TeamPresetControlMode | null;
  parallel_limit?: number | null;
  mode?: TeamPresetAssemblyMode;
  members: Record<string, TeamPresetMember>;
};

export type TeamPresetsResponse = { default_preset_id: string | null; items: TeamPreset[] };

export type ApplyTeamPresetResult = {
  command_id?: string;
  preset_id: string;
  applied_preset_id?: string;
  applied_preset_name?: string;
  recommended_coordinator_instance_id?: string | null;
  control_mode?: TeamPresetControlMode | null;
  applied: boolean;
  members: Record<string, TeamPresetMember>;
  notices: string[];
};

export type TeamPresetDeleteReceipt = {
  id: string;
  removed: boolean;
  deleted?: boolean;
  default_preset_id?: string | null;
};

export type TeamPresetDefaultReceipt = { default_preset_id: string | null };
