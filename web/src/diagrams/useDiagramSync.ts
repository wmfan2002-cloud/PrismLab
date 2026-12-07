import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { subscribeServiceEvent } from '../events/serviceEventStream';
import {
  canRedo,
  canUndo,
  createHistory,
  diffDiagramPages,
  pushHistory,
  redoHistory,
  replaceHistoryPresent,
  undoHistory,
  type HistoryState,
} from './history';
import { createBlankDiagram, parseDrawioXml, serializeDrawioXml } from './mxCodec';
import type {
  AgentHighlightState,
  DiagramConflictInfo,
  DiagramDocument,
  DiagramPage,
  DiagramSyncClient,
  DiagramSyncStatus,
} from './types';

export interface UseDiagramSyncOptions {
  projectId: string;
  path: string;
  client?: DiagramSyncClient;
  /** Optional XML content for offline or read-only snapshot preview (e.g. MaterialPreview). */
  initialXml?: string;
  readOnly?: boolean;
  /** Auto-save debounce delay in milliseconds (defaults to 650ms). */
  autosaveMs?: number;
}

export interface UseDiagramSyncResult {
  doc: DiagramDocument | null;
  activePage: DiagramPage | null;
  rawXml: string;
  etag: string | null;
  status: DiagramSyncStatus;
  error: string | null;
  conflict: DiagramConflictInfo | null;
  agentHighlight: AgentHighlightState;
  canUndo: boolean;
  canRedo: boolean;
  mutateDocument: (updater: (doc: DiagramDocument) => DiagramDocument) => void;
  replaceLiveDocument: (nextDoc: DiagramDocument) => void;
  commitLiveDocument: (beforeDoc: DiagramDocument, afterDoc: DiagramDocument) => void;
  setActivePageId: (pageId: string) => void;
  undo: () => void;
  redo: () => void;
  saveNow: () => Promise<void>;
  flushSave: () => Promise<void>;
  reload: () => Promise<void>;
  acceptRemote: () => Promise<void>;
  overwriteWithLocal: () => Promise<void>;
  applyRawXml: (xml: string) => Promise<void>;
}

const EMPTY_HIGHLIGHT: AgentHighlightState = {
  addedIds: new Set<string>(),
  updatedIds: new Set<string>(),
};

function isConflictFailure(err: unknown): {
  isConflict: boolean;
  currentEtag?: string;
  currentXml?: string;
} {
  if (!err || typeof err !== 'object') return { isConflict: false };
  const candidate = err as {
    status?: unknown;
    code?: unknown;
    currentEtag?: unknown;
    current_etag?: unknown;
    currentXml?: unknown;
    current_xml?: unknown;
    message?: unknown;
  };
  const code = typeof candidate.code === 'string' ? candidate.code.toLowerCase() : '';
  const isConflict =
    candidate.status === 409 ||
    candidate.status === 412 ||
    code === 'conflict' ||
    code === 'etag_mismatch' ||
    code === 'version_conflict' ||
    code === 'precondition_failed';
  if (!isConflict) return { isConflict: false };
  const currentEtag =
    typeof candidate.currentEtag === 'string'
      ? candidate.currentEtag
      : typeof candidate.current_etag === 'string'
        ? candidate.current_etag
        : undefined;
  const currentXml =
    typeof candidate.currentXml === 'string'
      ? candidate.currentXml
      : typeof candidate.current_xml === 'string'
        ? candidate.current_xml
        : undefined;
  return { isConflict: true, currentEtag, currentXml };
}

function formatErrorMessage(err: unknown, fallback: string): string {
  if (err instanceof Error && err.message.trim()) return err.message;
  if (err && typeof err === 'object' && 'message' in err && typeof (err as { message: unknown }).message === 'string') {
    const msg = (err as { message: string }).message.trim();
    if (msg) return msg;
  }
  return fallback;
}

function preserveActivePage(nextDoc: DiagramDocument, preferredPageId?: string): DiagramDocument {
  if (preferredPageId && nextDoc.pages.some(p => p.id === preferredPageId)) {
    return { ...nextDoc, activePageId: preferredPageId };
  }
  return nextDoc;
}

export function useDiagramSync({
  projectId,
  path,
  client,
  initialXml,
  readOnly = false,
  autosaveMs = 650,
}: UseDiagramSyncOptions): UseDiagramSyncResult {
  const [history, setHistory] = useState<HistoryState<DiagramDocument | null>>(() => createHistory(null));
  const [rawXml, setRawXml] = useState<string>(initialXml ?? '');
  const [etag, setEtag] = useState<string | null>(null);
  const [status, setStatus] = useState<DiagramSyncStatus>('loading');
  const [error, setError] = useState<string | null>(null);
  const [conflict, setConflict] = useState<DiagramConflictInfo | null>(null);
  const [agentHighlight, setAgentHighlight] = useState<AgentHighlightState>(EMPTY_HIGHLIGHT);

  const doc = history.present;

  const historyRef = useRef<HistoryState<DiagramDocument | null>>(history);
  historyRef.current = history;
  const readOnlyRef = useRef<boolean>(readOnly);
  readOnlyRef.current = readOnly;
  const docRef = useRef<DiagramDocument | null>(doc);
  docRef.current = doc;
  const etagRef = useRef<string | null>(etag);
  etagRef.current = etag;
  const conflictRef = useRef<DiagramConflictInfo | null>(conflict);
  conflictRef.current = conflict;
  const lastSelfWriteEtagRef = useRef<string | null>(null);
  const lastSyncedXmlRef = useRef<string>(initialXml ?? '');
  const dirtyRef = useRef<boolean>(false);
  const savingRef = useRef<boolean>(false);
  const inFlightSaveRef = useRef<Promise<void> | null>(null);
  const mountedRef = useRef<boolean>(true);
  const autosaveTimerRef = useRef<number | undefined>(undefined);
  const remoteCheckTimerRef = useRef<number | undefined>(undefined);
  const highlightTimerRef = useRef<number | undefined>(undefined);
  const agentStatusTimerRef = useRef<number | undefined>(undefined);
  const loadSeqRef = useRef<number>(0);

  const clearTimers = useCallback(() => {
    window.clearTimeout(autosaveTimerRef.current);
    autosaveTimerRef.current = undefined;
    window.clearTimeout(remoteCheckTimerRef.current);
    remoteCheckTimerRef.current = undefined;
  }, []);

  const flashAgentHighlight = useCallback((prevPage: DiagramPage | null, nextPage: DiagramPage | null) => {
    const diff = diffDiagramPages(prevPage, nextPage);
    if (diff.addedIds.size === 0 && diff.updatedIds.size === 0) return;

    window.clearTimeout(highlightTimerRef.current);
    setAgentHighlight(diff);
    highlightTimerRef.current = window.setTimeout(() => {
      if (mountedRef.current) {
        setAgentHighlight(EMPTY_HIGHLIGHT);
      }
    }, 1800);
  }, []);

  const flashAgentStatus = useCallback(() => {
    window.clearTimeout(agentStatusTimerRef.current);
    setStatus('agent-updated');
    agentStatusTimerRef.current = window.setTimeout(() => {
      if (mountedRef.current && !dirtyRef.current && !savingRef.current) {
        setStatus(current => (current === 'agent-updated' ? 'synced' : current));
      }
    }, 3200);
  }, []);

  const performSave = useCallback(
    async (targetDoc: DiagramDocument, force = false) => {
      if (readOnlyRef.current || !client) return;
      window.clearTimeout(autosaveTimerRef.current);
      autosaveTimerRef.current = undefined;

      const saveLoadSeq = loadSeqRef.current;
      const xml = serializeDrawioXml(targetDoc);
      setRawXml(xml);
      savingRef.current = true;
      setStatus('saving');
      setError(null);

      const run = (async () => {
        try {
          const result = await client.writeDiagram(projectId, path, xml, {
            expectedEtag: force ? undefined : (etagRef.current ?? undefined),
            force,
          });
          if (!mountedRef.current || saveLoadSeq !== loadSeqRef.current) return;
          etagRef.current = result.etag;
          lastSelfWriteEtagRef.current = result.etag;
          lastSyncedXmlRef.current = xml;
          setEtag(result.etag);
          savingRef.current = false;
          conflictRef.current = null;
          setConflict(null);
          if (docRef.current === targetDoc) {
            dirtyRef.current = false;
            setStatus('synced');
          } else {
            dirtyRef.current = true;
            setStatus('dirty');
            autosaveTimerRef.current = window.setTimeout(() => {
              autosaveTimerRef.current = undefined;
              const latestDoc = docRef.current;
              if (
                latestDoc &&
                dirtyRef.current &&
                !savingRef.current &&
                !conflictRef.current &&
                !readOnlyRef.current
              ) {
                void performSave(latestDoc, false);
              }
            }, autosaveMs);
          }
        } catch (err) {
          if (!mountedRef.current || saveLoadSeq !== loadSeqRef.current) return;
          savingRef.current = false;
          const parsedConflict = isConflictFailure(err);
          if (parsedConflict.isConflict) {
            let remoteEtag = parsedConflict.currentEtag;
            let remoteXml = parsedConflict.currentXml;
            if (!remoteXml) {
              try {
                const latest = await client.readDiagram(projectId, path);
                if (latest) {
                  remoteEtag = latest.etag;
                  remoteXml = latest.xml;
                }
              } catch {
                // Keep conflict banner even if secondary read fails
              }
            }
            if (!mountedRef.current || saveLoadSeq !== loadSeqRef.current) return;
            const nextConflict: DiagramConflictInfo = {
              remoteEtag,
              remoteXml,
              message: '助手或外部已更新此图表',
            };
            conflictRef.current = nextConflict;
            setConflict(nextConflict);
            setStatus('conflict');
            return;
          }
          setError(formatErrorMessage(err, '保存图表失败，请稍后重试。'));
          setStatus('error');
        }
      })();

      inFlightSaveRef.current = run;
      try {
        await run;
      } finally {
        if (inFlightSaveRef.current === run) {
          inFlightSaveRef.current = null;
        }
      }
    },
    [autosaveMs, client, path, projectId]
  );

  const scheduleAutosave = useCallback(
    (nextDoc: DiagramDocument) => {
      const xml = serializeDrawioXml(nextDoc);
      setRawXml(xml);
      if (readOnlyRef.current || !client) {
        return;
      }
      dirtyRef.current = true;
      setStatus(current => (current === 'conflict' ? 'conflict' : 'dirty'));
      window.clearTimeout(autosaveTimerRef.current);
      autosaveTimerRef.current = undefined;
      if (conflictRef.current) {
        // Never silently clobber while an unresolved remote conflict exists
        return;
      }
      autosaveTimerRef.current = window.setTimeout(() => {
        autosaveTimerRef.current = undefined;
        const latestDoc = docRef.current;
        if (
          latestDoc &&
          dirtyRef.current &&
          !savingRef.current &&
          !conflictRef.current &&
          !readOnlyRef.current
        ) {
          void performSave(latestDoc, false);
        }
      }, autosaveMs);
    },
    [autosaveMs, client, performSave]
  );

  // Initial load / reload when projectId, path, or initialXml changes (readOnly is intentionally tracked via ref so transient disconnects/locks never wipe local edits or history).
  const loadDocument = useCallback(
    async (options?: { preferServer?: boolean }) => {
      const seq = ++loadSeqRef.current;
      clearTimers();
      dirtyRef.current = false;
      savingRef.current = false;
      conflictRef.current = null;
      setConflict(null);
      setError(null);
      setStatus('loading');

      try {
        let xmlToParse: string;
        let loadedEtag: string | null = null;

        const useInitialSnapshot =
          initialXml !== undefined &&
          (!client || (readOnlyRef.current && !options?.preferServer));

        if (useInitialSnapshot) {
          xmlToParse = initialXml;
        } else if (client) {
          const res = await client.readDiagram(projectId, path);
          if (!res) {
            throw new Error('未能读取 .drawio 图表内容。');
          }
          xmlToParse = res.xml;
          loadedEtag = res.etag;
        } else {
          xmlToParse = serializeDrawioXml(createBlankDiagram());
        }

        const parsed = await parseDrawioXml(xmlToParse);
        if (!mountedRef.current || seq !== loadSeqRef.current) return;

        const normalizedXml = xmlToParse.trim() ? xmlToParse : serializeDrawioXml(parsed);
        const nextHistory = createHistory<DiagramDocument | null>(parsed);
        etagRef.current = loadedEtag;
        lastSyncedXmlRef.current = normalizedXml;
        historyRef.current = nextHistory;
        docRef.current = parsed;
        setEtag(loadedEtag);
        setRawXml(normalizedXml);
        setHistory(nextHistory);
        setStatus('synced');
      } catch (err) {
        if (!mountedRef.current || seq !== loadSeqRef.current) return;
        setError(formatErrorMessage(err, '无法加载 .drawio 图表文件。'));
        setStatus('error');
      }
    },
    [clearTimers, client, initialXml, path, projectId]
  );

  const reloadDocument = useCallback(async () => {
    window.clearTimeout(autosaveTimerRef.current);
    autosaveTimerRef.current = undefined;
    await loadDocument({ preferServer: true });
  }, [loadDocument]);

  useEffect(() => {
    mountedRef.current = true;
    void loadDocument();
    return () => {
      // Best-effort flush before clearing timers so edits within the 650ms debounce window are never silently lost.
      if (
        dirtyRef.current &&
        !savingRef.current &&
        !conflictRef.current &&
        docRef.current &&
        !readOnlyRef.current &&
        client
      ) {
        const pendingDoc = docRef.current;
        const expectedEtag = etagRef.current ?? undefined;
        dirtyRef.current = false;
        savingRef.current = true;
        try {
          const xml = serializeDrawioXml(pendingDoc);
          void client
            .writeDiagram(projectId, path, xml, { expectedEtag, force: false })
            .catch(() => undefined);
        } catch {
          // Ignore serialization failure during unmount cleanup
        }
      }
      mountedRef.current = false;
      clearTimers();
      window.clearTimeout(highlightTimerRef.current);
      window.clearTimeout(agentStatusTimerRef.current);
    };
  }, [clearTimers, client, loadDocument, path, projectId]);

  // Subscribe to PrismLab FeedStream push invalidations for live Agent edits
  const checkRemoteUpdate = useCallback(async () => {
    if (!client || !mountedRef.current || savingRef.current) return;
    try {
      const remote = await client.readDiagram(projectId, path, undefined, etagRef.current);
      if (!mountedRef.current || remote === null) return;

      const etagChanged = Boolean(remote.etag) && remote.etag !== etagRef.current;
      const xmlChanged = !remote.etag && remote.xml !== lastSyncedXmlRef.current;
      if (!etagChanged && !xmlChanged) return;
      if (remote.etag && remote.etag === lastSelfWriteEtagRef.current) {
        etagRef.current = remote.etag;
        setEtag(remote.etag);
        return;
      }

      if (dirtyRef.current) {
        window.clearTimeout(autosaveTimerRef.current);
        autosaveTimerRef.current = undefined;
        const nextConflict: DiagramConflictInfo = {
          remoteEtag: remote.etag,
          remoteXml: remote.xml,
          message: '助手或外部已更新此图表',
        };
        conflictRef.current = nextConflict;
        setConflict(nextConflict);
        setStatus('conflict');
        return;
      }

      const prevDoc = docRef.current;
      const prevActive = prevDoc?.pages.find(p => p.id === prevDoc.activePageId) ?? prevDoc?.pages[0] ?? null;
      const parsed = preserveActivePage(await parseDrawioXml(remote.xml), prevDoc?.activePageId);
      if (!mountedRef.current) return;

      const nextActive = parsed.pages.find(p => p.id === parsed.activePageId) ?? parsed.pages[0] ?? null;
      const nextHistory = replaceHistoryPresent(historyRef.current, parsed);
      etagRef.current = remote.etag;
      lastSyncedXmlRef.current = remote.xml;
      historyRef.current = nextHistory;
      docRef.current = parsed;
      setEtag(remote.etag);
      setRawXml(remote.xml);
      setHistory(nextHistory);
      flashAgentHighlight(prevActive, nextActive);
      flashAgentStatus();
    } catch {
      // Transient read failure on push invalidation should not disrupt current editing session
    }
  }, [client, flashAgentHighlight, flashAgentStatus, path, projectId]);

  useEffect(() => {
    if (!client) return;
    let dirtyWhileHidden = false;
    const scheduleCheck = () => {
      if (!mountedRef.current) return;
      if (document.visibilityState === 'hidden' || document.hidden) {
        dirtyWhileHidden = true;
        return;
      }
      window.clearTimeout(remoteCheckTimerRef.current);
      remoteCheckTimerRef.current = window.setTimeout(() => {
        remoteCheckTimerRef.current = undefined;
        if (mountedRef.current && document.visibilityState !== 'hidden' && !document.hidden) {
          void checkRemoteUpdate();
        }
      }, 1500);
    };
    const onVisibilityChange = () => {
      if (document.visibilityState === 'hidden' || document.hidden) {
        window.clearTimeout(remoteCheckTimerRef.current);
        remoteCheckTimerRef.current = undefined;
        return;
      }
      if (dirtyWhileHidden && mountedRef.current) {
        dirtyWhileHidden = false;
        void checkRemoteUpdate();
      }
    };
    const unsubConv = subscribeServiceEvent('conversation', payload => {
      if (payload.project_id === projectId) scheduleCheck();
    });
    const unsubResync = subscribeServiceEvent('resync', () => {
      scheduleCheck();
    });
    document.addEventListener('visibilitychange', onVisibilityChange);
    return () => {
      unsubConv();
      unsubResync();
      document.removeEventListener('visibilitychange', onVisibilityChange);
      window.clearTimeout(remoteCheckTimerRef.current);
      remoteCheckTimerRef.current = undefined;
    };
  }, [checkRemoteUpdate, client, projectId]);

  const mutateDocument = useCallback(
    (updater: (current: DiagramDocument) => DiagramDocument) => {
      if (readOnlyRef.current) return;
      const current = docRef.current;
      if (!current) return;
      const next = updater(current);
      if (Object.is(current, next)) return;
      const nextHistory = pushHistory(historyRef.current, next);
      historyRef.current = nextHistory;
      docRef.current = next;
      setHistory(nextHistory);
      scheduleAutosave(next);
    },
    [scheduleAutosave]
  );

  const replaceLiveDocument = useCallback((nextDoc: DiagramDocument) => {
    if (readOnlyRef.current) return;
    const nextHistory = replaceHistoryPresent(historyRef.current, nextDoc);
    historyRef.current = nextHistory;
    docRef.current = nextDoc;
    setHistory(nextHistory);
  }, []);

  const commitLiveDocument = useCallback(
    (beforeDoc: DiagramDocument, afterDoc: DiagramDocument) => {
      if (readOnlyRef.current) return;
      if (Object.is(beforeDoc, afterDoc)) return;
      const nextHistory = pushHistory(replaceHistoryPresent(historyRef.current, beforeDoc), afterDoc);
      historyRef.current = nextHistory;
      docRef.current = afterDoc;
      setHistory(nextHistory);
      scheduleAutosave(afterDoc);
    },
    [scheduleAutosave]
  );

  const setActivePageId = useCallback((pageId: string) => {
    const prev = historyRef.current;
    if (!prev.present || prev.present.activePageId === pageId) return;
    if (!prev.present.pages.some(p => p.id === pageId)) return;
    const next = { ...prev.present, activePageId: pageId };
    const nextHistory = replaceHistoryPresent(prev, next);
    historyRef.current = nextHistory;
    docRef.current = next;
    setHistory(nextHistory);
  }, []);

  const undo = useCallback(() => {
    if (readOnlyRef.current) return;
    const prev = historyRef.current;
    if (!canUndo(prev)) return;
    const nextState = undoHistory(prev);
    historyRef.current = nextState;
    docRef.current = nextState.present;
    setHistory(nextState);
    if (nextState.present) {
      scheduleAutosave(nextState.present);
    }
  }, [scheduleAutosave]);

  const redo = useCallback(() => {
    if (readOnlyRef.current) return;
    const prev = historyRef.current;
    if (!canRedo(prev)) return;
    const nextState = redoHistory(prev);
    historyRef.current = nextState;
    docRef.current = nextState.present;
    setHistory(nextState);
    if (nextState.present) {
      scheduleAutosave(nextState.present);
    }
  }, [scheduleAutosave]);

  const saveNow = useCallback(async () => {
    const current = docRef.current;
    if (!current || readOnlyRef.current || !client) return;
    await performSave(current, false);
  }, [client, performSave]);

  const flushSave = useCallback(async () => {
    window.clearTimeout(autosaveTimerRef.current);
    autosaveTimerRef.current = undefined;
    if (inFlightSaveRef.current) {
      try {
        await inFlightSaveRef.current;
      } catch {
        // Error state already captured by performSave
      }
    }
    if (readOnlyRef.current || !client || conflictRef.current) return;
    const current = docRef.current;
    if (current && dirtyRef.current && !savingRef.current) {
      await performSave(current, false);
    }
  }, [client, performSave]);

  const acceptRemote = useCallback(async () => {
    window.clearTimeout(autosaveTimerRef.current);
    autosaveTimerRef.current = undefined;
    try {
      const prevDoc = docRef.current;
      const prevActive = prevDoc?.pages.find(p => p.id === prevDoc.activePageId) ?? prevDoc?.pages[0] ?? null;

      let remoteXml = conflictRef.current?.remoteXml;
      let remoteEtag = conflictRef.current?.remoteEtag ?? null;
      if (!remoteXml && client) {
        const res = await client.readDiagram(projectId, path);
        if (res) {
          remoteXml = res.xml;
          remoteEtag = res.etag;
        }
      }
      if (!remoteXml) {
        await reloadDocument();
        return;
      }

      const parsed = preserveActivePage(await parseDrawioXml(remoteXml), prevDoc?.activePageId);
      if (!mountedRef.current) return;
      const nextActive = parsed.pages.find(p => p.id === parsed.activePageId) ?? parsed.pages[0] ?? null;
      const nextHistory = createHistory<DiagramDocument | null>(parsed);
      etagRef.current = remoteEtag;
      lastSyncedXmlRef.current = remoteXml;
      dirtyRef.current = false;
      conflictRef.current = null;
      historyRef.current = nextHistory;
      docRef.current = parsed;
      setEtag(remoteEtag);
      setRawXml(remoteXml);
      setConflict(null);
      setError(null);
      setHistory(nextHistory);
      flashAgentHighlight(prevActive, nextActive);
      setStatus('synced');
    } catch (err) {
      if (!mountedRef.current) return;
      setError(formatErrorMessage(err, '加载最新版本失败。'));
      setStatus('error');
    }
  }, [client, flashAgentHighlight, path, projectId, reloadDocument]);

  const overwriteWithLocal = useCallback(async () => {
    const current = docRef.current;
    if (!current || readOnlyRef.current || !client) return;
    await performSave(current, true);
  }, [client, performSave]);

  const applyRawXml = useCallback(
    async (xml: string) => {
      if (readOnlyRef.current) return;
      const parsed = preserveActivePage(await parseDrawioXml(xml), docRef.current?.activePageId);
      const markedDirty: DiagramDocument = {
        ...parsed,
        pages: parsed.pages.map(p => ({ ...p, dirty: true })),
      };
      const nextHistory = pushHistory(historyRef.current, markedDirty);
      historyRef.current = nextHistory;
      docRef.current = markedDirty;
      setHistory(nextHistory);
      setRawXml(xml);
      scheduleAutosave(markedDirty);
    },
    [scheduleAutosave]
  );

  const activePage = useMemo(() => {
    if (!doc) return null;
    return doc.pages.find(p => p.id === doc.activePageId) ?? doc.pages[0] ?? null;
  }, [doc]);

  return {
    doc,
    activePage,
    rawXml,
    etag,
    status,
    error,
    conflict,
    agentHighlight,
    canUndo: canUndo(history),
    canRedo: canRedo(history),
    mutateDocument,
    replaceLiveDocument,
    commitLiveDocument,
    setActivePageId,
    undo,
    redo,
    saveNow,
    flushSave,
    reload: reloadDocument,
    acceptRemote,
    overwriteWithLocal,
    applyRawXml,
  };
}
