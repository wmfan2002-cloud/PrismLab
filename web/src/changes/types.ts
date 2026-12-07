/** Totals from registered tool reports, scoped to one task and optionally one exact Run. */
export type RegisteredFileChange = {
  path: string; changes: string[]; completed_operations: number; unconfirmed_operations: number;
  additions: number | null; deletions: number | null;
  latest_activity_id: string; latest_run_id: string; latest_turn_id: string; latest_detail_id: string | null;
};
export type RegisteredTaskChanges = {
  task_id: string; run_id: string | null; items: RegisteredFileChange[];
  examined_operations: number; withheld_change_records: number; truncated: boolean;
};
