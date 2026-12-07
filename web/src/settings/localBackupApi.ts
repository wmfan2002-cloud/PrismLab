import type { BackupItem, BackupPreview, BackupSelection, LocalBackupList, LocalRestorePreview } from './localBackupTypes';

type Send = <T>(path: string, body: unknown, method: 'GET' | 'POST', options?: { signal?: AbortSignal; timeoutMs?: number }) => Promise<T>;

/** ApiClient retains authentication, exact error meanings and transport. */
export class LocalBackupApi {
  constructor(private readonly send: Send) {}
  list(signal?: AbortSignal) { return this.send<LocalBackupList>('/local-backups', undefined, 'GET', { signal }); }
  preview(selection: BackupSelection) { return this.send<BackupPreview>('/local-backups/preview', selection, 'POST', { timeoutMs: 60_000 }); }
  create(previewId: string) { return this.send<BackupItem>('/local-backups/create', { preview_id: previewId, confirmed: true }, 'POST', { timeoutMs: 180_000 }); }
  restorePreview(backupId: string) { return this.send<LocalRestorePreview>('/local-backups/restore-preview', { backup_id: backupId }, 'POST', { timeoutMs: 120_000 }); }
}
