export type DraftKind = 'composer' | 'references' | 'questions' | 'queue' | 'run' | 'approvals' | 'material_comments';
export type SavedDraft = { kind: DraftKind; key: string; version: string; write_id: string; value: unknown; updated_at_ms: string };
export type DraftSnapshot = { project_id: string; conversation_id: string; items: SavedDraft[] };
export type DraftWrite = { kind: DraftKind; key: string; expected_version: string; write_id: string; value: unknown };
export type DraftReceipt = { project_id: string; conversation_id: string; draft: SavedDraft };
