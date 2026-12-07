/**
 * Native drag-and-drop bridge for the PrismLab desktop shell.
 *
 * Syncs active project context to Rust via `desktopBridge.setDesktopDropContext` and
 * forwards Tauri `desktop:drop-hover`, `desktop:drop-folder`, and `desktop:drop-files`
 * events into the standard DOM CustomEvents while keeping the legacy window bridge intact.
 */
import { listenDesktopEvent, setDesktopDropContext } from './desktopBridge';

export const DESKTOP_DROP_READY = 'prismlab:desktop-drop-ready';
export const DESKTOP_DROP_HOVER = 'prismlab:desktop-drop-hover';
export const DESKTOP_DROP_FOLDER = 'prismlab:desktop-drop-folder';
export const DESKTOP_DROP_FILES = 'prismlab:desktop-drop-files';

export type DesktopDropHover =
  | { active: true; kind: 'folder' | 'files'; count: number }
  | { active: false };

export type DesktopDropFolder = {
  path: string;
};

export type DesktopDropError = {
  name: string;
  message: string;
};

export type DesktopDropFilesResult = {
  workspaceFiles: string[];
  uploaded: string[];
  errors: DesktopDropError[];
};

export type DesktopDropContext = {
  projectId: string;
  workspace: string;
  canAttachFiles: boolean;
};

export type DesktopDropBridge = {
  setHover: (hover: DesktopDropHover) => void;
  dropFolder: (path: string) => void;
  dropFiles: (result: DesktopDropFilesResult) => void;
};

declare global {
  interface Window {
    __PRISMLAB_DESKTOP_DROP__?: DesktopDropBridge;
    __PRISMLAB_DESKTOP_DROP_AVAILABLE__?: boolean;
    readonly __PRISMLAB_DESKTOP_DROP_CTX__?: Readonly<DesktopDropContext> | null;
  }
}

let activeContext: Readonly<DesktopDropContext> | null = null;
let installed = false;
let bridgeCleanups: (() => void)[] = [];
let installedBridge: DesktopDropBridge | null = null;

function normalizeHover(input: unknown): DesktopDropHover | null {
  if (!input || typeof input !== 'object' || Array.isArray(input)) return null;
  const value = input as Record<string, unknown>;
  if (value.active === false) {
    return { active: false };
  }
  if (
    value.active === true &&
    (value.kind === 'folder' || value.kind === 'files') &&
    typeof value.count === 'number' &&
    Number.isFinite(value.count) &&
    value.count >= 0
  ) {
    return {
      active: true,
      kind: value.kind,
      count: Math.floor(value.count),
    };
  }
  return null;
}

function stringList(value: unknown): string[] {
  if (!Array.isArray(value)) return [];
  return value.filter((item): item is string => typeof item === 'string' && item.length > 0);
}

function errorList(value: unknown): DesktopDropError[] {
  if (!Array.isArray(value)) return [];
  const list: DesktopDropError[] = [];
  for (const item of value) {
    if (!item || typeof item !== 'object' || Array.isArray(item)) continue;
    const record = item as Record<string, unknown>;
    if (typeof record.message === 'string' && record.message.length > 0) {
      list.push({
        name: typeof record.name === 'string' ? record.name : '',
        message: record.message,
      });
    }
  }
  return list;
}

function normalizeFilesResult(input: unknown): DesktopDropFilesResult | null {
  if (!input || typeof input !== 'object' || Array.isArray(input)) return null;
  const value = input as Record<string, unknown>;
  return {
    workspaceFiles: stringList(value.workspaceFiles),
    uploaded: stringList(value.uploaded),
    errors: errorList(value.errors),
  };
}

function attachDesktopDropEvents(bridge: DesktopDropBridge): void {
  for (const cleanup of bridgeCleanups) cleanup();
  bridgeCleanups = [
    listenDesktopEvent('desktop:drop-hover', payload => {
      bridge.setHover(payload);
    }),
    listenDesktopEvent('desktop:drop-folder', payload => {
      const path =
        typeof payload === 'string'
          ? payload
          : payload && typeof payload === 'object' && typeof payload.path === 'string'
            ? payload.path
            : '';
      if (path) bridge.dropFolder(path);
    }),
    listenDesktopEvent('desktop:drop-files', payload => {
      bridge.dropFiles(payload);
    }),
  ];
}

export function installDesktopDrop(): void {
  if (typeof window === 'undefined') return;
  if (installed && installedBridge) {
    if (bridgeCleanups.length === 0) {
      attachDesktopDropEvents(installedBridge);
    }
    return;
  }
  installed = true;

  const bridge: DesktopDropBridge = Object.freeze({
    setHover(input: DesktopDropHover) {
      const detail = normalizeHover(input);
      if (!detail) return;
      window.dispatchEvent(new CustomEvent<DesktopDropHover>(DESKTOP_DROP_HOVER, { detail }));
    },
    dropFolder(path: string) {
      if (typeof path !== 'string' || !path.trim()) return;
      window.dispatchEvent(
        new CustomEvent<DesktopDropFolder>(DESKTOP_DROP_FOLDER, { detail: { path } }),
      );
    },
    dropFiles(input: DesktopDropFilesResult) {
      const detail = normalizeFilesResult(input);
      if (!detail) return;
      window.dispatchEvent(new CustomEvent<DesktopDropFilesResult>(DESKTOP_DROP_FILES, { detail }));
    },
  });
  installedBridge = bridge;

  Object.defineProperty(window, '__PRISMLAB_DESKTOP_DROP__', {
    configurable: true,
    enumerable: false,
    value: bridge,
  });

  Object.defineProperty(window, '__PRISMLAB_DESKTOP_DROP_CTX__', {
    configurable: true,
    enumerable: false,
    get: () => activeContext,
  });

  attachDesktopDropEvents(bridge);
}

/** Rebinds Tauri drop event listeners after a bridge reset (used by desktop bridge tests). */
export function rebindDesktopDropEvents(): void {
  if (!installedBridge) {
    installDesktopDrop();
    return;
  }
  attachDesktopDropEvents(installedBridge);
}

installDesktopDrop();

/**
 * Register the active project context for native file drops.
 * Returns a cleanup callback that clears context only if it has not already been replaced.
 */
export function registerDesktopDropContext(ctx: DesktopDropContext | null): () => void {
  installDesktopDrop();
  const next: Readonly<DesktopDropContext> | null = ctx
    ? Object.freeze({
        projectId: ctx.projectId,
        workspace: ctx.workspace,
        canAttachFiles: Boolean(ctx.canAttachFiles),
      })
    : null;
  activeContext = next;
  setDesktopDropContext(
    next
      ? {
          projectId: next.projectId,
          workspace: next.workspace,
          canAttachFiles: next.canAttachFiles,
        }
      : null,
  );
  return () => {
    if (activeContext === next) {
      activeContext = null;
      setDesktopDropContext(null);
    }
  };
}
