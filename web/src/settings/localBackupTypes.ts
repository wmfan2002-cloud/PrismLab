export type BackupSelection = { configuration: boolean; lab_state: boolean };
export type BackupItem = {
  backup_id: string; created_at_ms: string; selection: BackupSelection; manifest_path: string;
  product_version: string; file_count: number; bytes: string; project_count: number;
  sanitized_fields: number; excluded_sensitive_files: number;
};
export type ConfigRestoreItem = { kind: string; id: string; name: string; outcome: string; required_fields: string[] };
export type ConfigRestoreSummary = {
  status: 'complete' | 'partial'; items: ConfigRestoreItem[];
  native_configuration: 'kept_current'; binding_key_available: boolean;
};
export type LocalRestoreReceipt = {
  restore_id: string; manifest_path: string; receipt_path: string;
  status: 'preparing' | 'needs_attention' | 'complete' | 'partial' | 'rolled_back';
  selection: BackupSelection; configuration: ConfigRestoreSummary | null; lab_state: string;
  excluded_sensitive_files: number; native_configuration: string; rollback_command: string;
  completed_at_ms?: string; files_restored?: number; message?: string;
};
export type LocalBackupList = { directory: string; configuration_available: boolean; items: BackupItem[]; last_restore: LocalRestoreReceipt | null };
export type BackupPreview = {
  preview_id: string; selection: BackupSelection; projects: { project_id: string; name: string; workspace: string; private_state: string }[];
  file_count: number; estimated_source_bytes: string; directory: string; expires_at_ms: string;
  content: string[]; excluded: string[]; credential_restore: string;
  schemas: Record<string, { schema: number; project_id: string | null; conversation_identity: string | null; application_id: number } | null>;
};
export type RestoreFilePreview = { path: string; operation: string; backup_bytes?: string; backup_schema?: number | null; current_schema?: number | null; compatible: boolean };
export type LocalRestorePreview = {
  backup_id: string; manifest_path: string; selection: BackupSelection; same_machine: boolean; original_paths_only: boolean;
  owner_active: boolean; configuration: ConfigRestoreSummary | null; files: RestoreFilePreview[];
  excluded_sensitive_files: number; restore_command: string; preview_command: string;
  state_after_restore: 'paused' | 'kept_current'; native_configuration: 'kept_current'; instructions: string; credential_instructions: string;
};
