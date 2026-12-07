import type { PdfZoom, ReadingPosition } from '../materials/reading';

export type WorkspaceFileTarget = {
  path: string;
  line?: number;
  endLine?: number;
  column?: number;
  page?: number;
};

/** A current workspace file explicitly attached to one message; it is not a saved material version. */
export type WorkspaceFileReference = { path: string; line?: number; end_line?: number };
export type WorkspaceFileMatch = WorkspaceFileReference & { preview?: string };
export type WorkspaceFileSearch = { items: WorkspaceFileMatch[]; truncated: boolean };
export type OpenEditorResult = { opened: boolean; editor?: string; message?: string };

/** Bytes returned by one authenticated, user-requested read; no material identity or version. */
export type WorkspaceFileSnapshot = {
  path: string;
  file_name: string;
  media_type: string;
  byte_length: string;
  read_at_ms: string;
  blob: Blob;
};

/** Window-local reading memory. A refresh replaces this snapshot only on an explicit reader action. */
export type WorkspaceFileReading = {
  key: string;
  snapshot?: WorkspaceFileSnapshot;
  filePreview?: { snapshot: WorkspaceFileSnapshot; text: string | null; displayText?: string; truncated: boolean; error?: string };
  positions: Record<string, ReadingPosition>;
  pdf?: { page: number; zoom: PdfZoom };
  mode?: 'preview' | 'source' | 'split';
  sourceLine?: number;
  lastTarget?: WorkspaceFileTarget;
};

export type WorkspaceFileView = { id: number; target: WorkspaceFileTarget; reading: WorkspaceFileReading };

export type OpenFileTab = {
  path: string;
  normalizedPath: string;
  fileName: string;
  target: WorkspaceFileTarget;
};

export type GitStageAction = 'stage' | 'unstage';
export type GitStageRequest = {
  action: GitStageAction;
  paths: string[];
};
export type GitStageResponse = {
  action: GitStageAction;
  paths: string[];
};

export type GitCommitRequest = {
  message: string;
  expected_head?: string | null;
  confirm: true;
};
export type GitCommitResponse = {
  head: string;
  summary: string;
  branch: string | null;
};

export type GitPushRequest = {
  expected_head: string;
  confirm: true;
  remote?: string | null;
  branch?: string | null;
};
export type GitPushResponse = {
  head: string;
  remote: string;
  branch: string;
};
