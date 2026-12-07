export type ProjectRelocationPreview = {
  token: string;
  project_id: string;
  old_workspace: string;
  new_workspace: string;
  private_state: string;
  backup_directory: string;
  conversation_count: number;
};

export type ProjectRelocationView = {
  command_id: string;
  status: 'prepared' | 'rolling_back' | 'completed' | 'rolled_back';
  preview: ProjectRelocationPreview;
  project: { project_id: string; name: string; workspace: string; private_state: string };
};

export type ProjectRelocationState = {
  /** With ?command= this is that exact operation, including a settled result. */
  pending: ProjectRelocationView | null;
  available: boolean;
  blocker: { code: string; message: string } | null;
};

export type ProjectRelocationWrite = { command_id: string; token: string };

export const relocationPending = (view: ProjectRelocationView | null | undefined) => view?.status === 'prepared' || view?.status === 'rolling_back';
