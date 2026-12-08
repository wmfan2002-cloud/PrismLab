import { fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { ApiClient } from '../api';
import LocalBackups from './LocalBackups';
import type { LocalBackupList, LocalRestorePreview } from './localBackupTypes';

const BACKUP_LIST: LocalBackupList = {
  directory: '/home/user/.prismlab/backups',
  configuration_available: true,
  items: [
    {
      backup_id: 'backup-1',
      created_at_ms: String(Date.UTC(2026, 11, 8, 9, 0)),
      selection: { configuration: true, lab_state: true },
      manifest_path: '/home/user/.prismlab/backups/backup-1/manifest.json',
      product_version: '0.2.5',
      file_count: 3,
      bytes: '4096',
      project_count: 1,
      sanitized_fields: 0,
      excluded_sensitive_files: 0,
    },
  ],
  last_restore: null,
};

const RESTORE_PREVIEW: LocalRestorePreview = {
  backup_id: 'backup-1',
  manifest_path: '/home/user/.prismlab/backups/backup-1/manifest.json',
  selection: { configuration: true, lab_state: true },
  same_machine: true,
  original_paths_only: true,
  owner_active: false,
  configuration: null,
  files: [],
  excluded_sensitive_files: 0,
  restore_command: 'prismlab restore --backup backup-1',
  preview_command: 'prismlab restore --preview --backup backup-1',
  state_after_restore: 'paused',
  native_configuration: 'kept_current',
  instructions: '',
  credential_instructions: '',
};

function makeApi(): ApiClient {
  return {
    localBackups: () => ({
      list: vi.fn().mockResolvedValue(BACKUP_LIST),
      preview: vi.fn(),
      create: vi.fn(),
      restorePreview: vi.fn().mockResolvedValue(RESTORE_PREVIEW),
    }),
  } as unknown as ApiClient;
}

afterEach(() => {
  vi.restoreAllMocks();
});

describe('LocalBackups platform wording', () => {
  it('shows PowerShell on Windows and 终端 on Linux/macOS in restore instructions', async () => {
    vi.spyOn(navigator, 'platform', 'get').mockReturnValue('');
    const ua = vi.spyOn(navigator, 'userAgent', 'get');

    for (const [agent, expected] of [
      [
        'Mozilla/5.0 (Windows NT 10.0; Win64; x64)',
        '在 PowerShell 中运行下面的命令；核对终端的最新漂移预览，按 Enter 才恢复。',
      ],
      [
        'Mozilla/5.0 (X11; Linux x86_64)',
        '在终端中运行下面的命令；核对终端的最新漂移预览，按 Enter 才恢复。',
      ],
      [
        'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)',
        '在终端中运行下面的命令；核对终端的最新漂移预览，按 Enter 才恢复。',
      ],
    ] as const) {
      ua.mockReturnValue(agent);
      const { unmount } = render(<LocalBackups api={makeApi()} connected />);
      const previewBtn = await screen.findByRole('button', { name: '预览恢复' });
      fireEvent.click(previewBtn);
      expect(await screen.findByText(expected)).toBeVisible();
      unmount();
    }
  });
});
