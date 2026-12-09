import React, { useCallback, useEffect, useRef, useState } from 'react';
import {
  computeReplaceCurrentOp,
  DocumentIrView,
  type DocumentEditorHandle,
  type EditorSelectionState,
} from './components/DocumentIrView';
import { EditorTopBar } from './components/EditorTopBar';
import { InspectorSidebar } from './components/InspectorSidebar';
import { MarkdownWorkspace } from './components/MarkdownWorkspace';
import { OutlineSidebar } from './components/OutlineSidebar';
import { PdfWorkspace, type FocusFieldRequest } from './components/PdfWorkspace';
import { Toolbar, type MarkdownViewMode } from './components/Toolbar';
import { WelcomeStage } from './components/WelcomeStage';
import { ThemeProvider, useTheme } from './theme/ThemeProvider';
import type {
  Block,
  DocumentIr,
  EditOperation,
  FormFieldUpdate,
  FormFieldValue,
  OpenedDocument,
  PdfExportMode,
  PdfOverlay,
  PdfOverlayTool,
  SampleDescriptor,
} from './types';
import { replaceExtension, triggerBlobDownload } from './utils/download';
import {
  buildInitialInspectionFormValues,
  buildPdfExportFilename,
  cloneFormValue,
  cloneFormValuesMap,
  computeDirtyFields,
  formValuesEqual,
} from './utils/pdfForms';
import {
  cloneOverlays,
  DEFAULT_OVERLAY_STYLE,
  makeOverlayId,
  nudgeOverlayRect,
  overlaysEqual,
  scaleMarkOverlayRect,
  type OverlayDefaultStyle,
} from './utils/pdfOverlays';
import { orbClient } from './worker/client';

const MAX_UNDO_DEPTH = 60;

const EMPTY_SELECTION: EditorSelectionState = {
  activeBlockId: null,
  blockType: null,
  headingLevel: null,
  listKind: null,
  align: 'left',
  indentLevel: 0,
  canAlign: false,
  canIndent: false,
  inTable: false,
  tableRow: null,
  tableCol: null,
  tableRowCount: 0,
  tableColCount: 0,
  textStyle: {},
  hasTextSelection: false,
  selectedText: '',
  activeLinkText: '',
};

function fileToBase64(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const result = String(reader.result ?? '');
      const commaIdx = result.indexOf(',');
      resolve(commaIdx >= 0 ? result.slice(commaIdx + 1) : result);
    };
    reader.onerror = () => reject(new Error('Failed to read image file.'));
    reader.readAsDataURL(file);
  });
}

function makeBlockUid(prefix: string): string {
  return `${prefix}-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 7)}`;
}

interface HistoryEntry {
  ir: DocumentIr;
  filename: string | null;
}

interface PdfEditSnapshot {
  values: Record<string, FormFieldValue>;
  overlays: PdfOverlay[];
}

interface EnqueueWordOpsOptions {
  syncDom?: boolean;
  skipIfUnchanged?: boolean;
  afterFilename?: string;
  skipIfRenameNoop?: boolean;
  onResult?: (changed: boolean) => void;
}

const OrbAppInner: React.FC = () => {
  const { resolvedTheme, mode } = useTheme();
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const imageInputRef = useRef<HTMLInputElement | null>(null);
  const mdDebounceRef = useRef<number | null>(null);
  const editorRef = useRef<DocumentEditorHandle | null>(null);
  const docRef = useRef<OpenedDocument | null>(null);
  const filenameRef = useRef<string | null>(null);
  const editQueueRef = useRef<Promise<void>>(Promise.resolve());
  const docSessionIdRef = useRef(0);
  const openRequestIdRef = useRef(0);
  const exportRequestIdRef = useRef(0);
  const exportBusyRef = useRef(false);
  const replaceRequestIdRef = useRef(0);
  const replaceBusyRef = useRef(false);
  const rawBytesRef = useRef<Uint8Array | null>(null);
  const trustedRootsPemRef = useRef<string[]>([]);
  const reverifyRequestIdRef = useRef(0);
  const pdfEditRevRef = useRef(0);
  const pdfOverlaysEditRevRef = useRef(0);
  const pdfFieldEditRevsRef = useRef<Map<string, number>>(new Map());
  const pdfInitialFormValuesRef = useRef<Record<string, FormFieldValue>>({});
  const pdfFormValuesRef = useRef<Record<string, FormFieldValue>>({});
  const pdfInitialOverlaysRef = useRef<PdfOverlay[]>([]);
  const pdfOverlaysRef = useRef<PdfOverlay[]>([]);
  const pdfActiveOverlayToolRef = useRef<PdfOverlayTool>('select');
  const pdfSelectedOverlayIdRef = useRef<string | null>(null);
  const pdfUndoStackRef = useRef<PdfEditSnapshot[]>([]);
  const pdfRedoStackRef = useRef<PdfEditSnapshot[]>([]);
  const pdfLastEditMetaRef = useRef<{ fieldName: string; timestamp: number } | null>(null);
  const findActiveIndexRef = useRef(0);
  const markdownDraftRef = useRef('');
  const undoStackRef = useRef<HistoryEntry[]>([]);
  const redoStackRef = useRef<HistoryEntry[]>([]);

  const [docSessionId, setDocSessionId] = useState(0);
  const [externalSyncRev, setExternalSyncRev] = useState(0);
  const [samples, setSamples] = useState<SampleDescriptor[]>([]);
  const [samplesStatus, setSamplesStatus] = useState<'loading' | 'ready' | 'error'>('loading');
  const [loadingSampleId, setLoadingSampleId] = useState<string | null>(null);
  const [creatingDoc, setCreatingDoc] = useState(false);
  const [filename, setFilename] = useState<string | null>(null);
  const [rawBytes, setRawBytes] = useState<Uint8Array | null>(null);
  const [doc, setDoc] = useState<OpenedDocument | null>(null);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [statusNotice, setStatusNotice] = useState<string | null>(null);

  // Navigation & view state
  const [zoom, setZoom] = useState(1);
  const [currentPage, setCurrentPage] = useState(0);
  const [jumpToPageRequest, setJumpToPageRequest] = useState<{
    page: number;
    nonce: number;
  } | null>(null);
  const [focusFieldRequest, setFocusFieldRequest] = useState<FocusFieldRequest | null>(null);
  const [mdMode, setMdMode] = useState<MarkdownViewMode>('split');
  const [wordEditMode, setWordEditMode] = useState(true);
  const [showFormattingBar, setShowFormattingBar] = useState(true);
  const [showOutline, setShowOutline] = useState(true);
  const [showInspector, setShowInspector] = useState(true);
  const [inspectorTab, setInspectorTab] = useState<'signatures' | 'forms'>('signatures');

  // Editor state
  const [autoFocusNonce, setAutoFocusNonce] = useState(0);
  const [editorSelection, setEditorSelection] = useState<EditorSelectionState>(EMPTY_SELECTION);
  const [undoStack, setUndoStack] = useState<HistoryEntry[]>([]);
  const [redoStack, setRedoStack] = useState<HistoryEntry[]>([]);
  const [findOpen, setFindOpen] = useState(false);
  const [findFocusNonce, setFindFocusNonce] = useState(0);
  const [findFocusTarget, setFindFocusTarget] = useState<'find' | 'replace'>('find');
  const [findQuery, setFindQuery] = useState('');
  const [findCaseSensitive, setFindCaseSensitive] = useState(false);
  const [findMatchCount, setFindMatchCount] = useState(0);
  const [findActiveIndex, setFindActiveIndex] = useState(0);
  const [replaceBusy, setReplaceBusy] = useState(false);
  const [linkOpen, setLinkOpen] = useState(false);

  // Editing & verification state
  const [markdownDraft, setMarkdownDraft] = useState('');
  const [dirtyDoc, setDirtyDoc] = useState(false);
  const [pdfFormValues, setPdfFormValues] = useState<Record<string, FormFieldValue>>({});
  const [pdfDirtyFields, setPdfDirtyFields] = useState<Set<string>>(new Set());
  const [pdfOverlays, setPdfOverlays] = useState<PdfOverlay[]>([]);
  const [pdfOverlaysDirty, setPdfOverlaysDirty] = useState(false);
  const [pdfActiveOverlayTool, setPdfActiveOverlayTool] = useState<PdfOverlayTool>('select');
  const [pdfSelectedOverlayId, setPdfSelectedOverlayId] = useState<string | null>(null);
  const [pdfOverlayDefaultStyle, setPdfOverlayDefaultStyle] =
    useState<OverlayDefaultStyle>(DEFAULT_OVERLAY_STYLE);
  const [pdfUndoDepth, setPdfUndoDepth] = useState(0);
  const [pdfRedoDepth, setPdfRedoDepth] = useState(0);
  const [pdfHighlightFields, setPdfHighlightFields] = useState(true);
  const [pdfActiveFieldName, setPdfActiveFieldName] = useState<string | null>(null);
  const [trustedRootsPem, setTrustedRootsPem] = useState<string[]>([]);
  const [exportBusy, setExportBusy] = useState(false);
  const [isDragging, setIsDragging] = useState(false);

  docRef.current = doc;
  rawBytesRef.current = rawBytes;
  trustedRootsPemRef.current = trustedRootsPem;
  findActiveIndexRef.current = findActiveIndex;
  markdownDraftRef.current = markdownDraft;
  pdfFormValuesRef.current = pdfFormValues;
  pdfOverlaysRef.current = pdfOverlays;
  pdfActiveOverlayToolRef.current = pdfActiveOverlayTool;
  pdfSelectedOverlayIdRef.current = pdfSelectedOverlayId;
  const isDirty = doc?.kind === 'pdf' ? pdfDirtyFields.size > 0 || pdfOverlaysDirty : dirtyDoc;

  const clearMarkdownDebounce = useCallback(() => {
    if (mdDebounceRef.current !== null) {
      window.clearTimeout(mdDebounceRef.current);
      mdDebounceRef.current = null;
    }
  }, []);

  useEffect(() => {
    return () => {
      clearMarkdownDebounce();
    };
  }, [clearMarkdownDebounce]);

  useEffect(() => {
    orbClient
      .listSamples()
      .then((list) => {
        setSamples(list);
        setSamplesStatus('ready');
      })
      .catch((err) => {
        setSamplesStatus('error');
        setErrorMsg(`Failed to initialize Rust WASM engine: ${err.message}`);
      });
  }, []);

  const confirmDiscardIfDirty = useCallback((): boolean => {
    const hasPending = Boolean(editorRef.current?.hasPendingEdits());
    if (!isDirty && !hasPending) return true;
    return window.confirm('You have unsaved edits. Discard them and continue?');
  }, [isDirty]);

  const resetHistory = useCallback(() => {
    undoStackRef.current = [];
    redoStackRef.current = [];
    setUndoStack([]);
    setRedoStack([]);
  }, []);

  const resetPdfFormHistory = useCallback(() => {
    pdfUndoStackRef.current = [];
    pdfRedoStackRef.current = [];
    pdfLastEditMetaRef.current = null;
    setPdfUndoDepth(0);
    setPdfRedoDepth(0);
  }, []);

  const hydrateOpened = useCallback(
    (
      opened: OpenedDocument,
      name: string,
      bytes: Uint8Array | null,
      options?: { isNewBlank?: boolean },
    ) => {
      // Discard any pending debounce timers from previous document and bump session id
      clearMarkdownDebounce();
      editorRef.current?.discardPendingEdits();
      exportRequestIdRef.current += 1;
      exportBusyRef.current = false;
      setExportBusy(false);
      replaceRequestIdRef.current += 1;
      replaceBusyRef.current = false;
      setReplaceBusy(false);
      reverifyRequestIdRef.current += 1;
      pdfEditRevRef.current = 0;
      pdfOverlaysEditRevRef.current = 0;
      pdfFieldEditRevsRef.current.clear();
      setCreatingDoc(false);
      setLoadingSampleId(null);
      docSessionIdRef.current += 1;
      setDocSessionId(docSessionIdRef.current);

      filenameRef.current = name;
      setFilename(name);
      rawBytesRef.current = bytes;
      setRawBytes(bytes);
      setDoc(opened);
      docRef.current = opened;
      setErrorMsg(null);
      setStatusNotice(null);
      setZoom(1);
      setCurrentPage(0);
      setDirtyDoc(false);
      resetHistory();
      resetPdfFormHistory();
      setFindOpen(false);
      setFindQuery('');
      setFindCaseSensitive(false);
      setFindMatchCount(0);
      setFindActiveIndex(0);
      setLinkOpen(false);
      setEditorSelection(EMPTY_SELECTION);
      setPdfDirtyFields(new Set());
      setPdfOverlays([]);
      setPdfOverlaysDirty(false);
      setPdfActiveOverlayTool('select');
      setPdfSelectedOverlayId(null);
      setPdfActiveFieldName(null);
      setFocusFieldRequest(null);
      setPdfHighlightFields(true);

      if (opened.kind === 'markdown') {
        setMarkdownDraft(opened.rawMarkdown);
        setMdMode('reading');
        setShowOutline(true);
        setShowInspector(false);
      } else if (opened.kind === 'word') {
        const isBlank = Boolean(options?.isNewBlank);
        setWordEditMode(true);
        setShowFormattingBar(true);
        setShowOutline(!isBlank && opened.ir.outline.length > 0);
        setShowInspector(!isBlank && opened.ir.metadata.diagnostics.length > 0);
        if (isBlank) {
          setAutoFocusNonce((n) => n + 1);
        }
      } else if (opened.kind === 'pdf') {
        setShowOutline(true);
        const initialForms = buildInitialInspectionFormValues(opened.inspection);
        pdfInitialFormValuesRef.current = cloneFormValuesMap(initialForms);
        pdfFormValuesRef.current = initialForms;
        setPdfFormValues(initialForms);

        const initialOverlays = cloneOverlays(opened.inspection.overlays ?? []);
        pdfInitialOverlaysRef.current = cloneOverlays(initialOverlays);
        pdfOverlaysRef.current = initialOverlays;
        setPdfOverlays(initialOverlays);
        setPdfOverlaysDirty(false);

        if (opened.inspection.hasSignatures) {
          setInspectorTab('signatures');
          setShowInspector(true);
        } else {
          // Open Forms & Fill tab for AcroForm, Dynamic XFA, AND flat PDFs (Fill & Overlay)
          setInspectorTab('forms');
          setShowInspector(true);
        }
      }
    },
    [clearMarkdownDebounce, resetHistory, resetPdfFormHistory],
  );

  const handleNewDocument = useCallback(async () => {
    if (!confirmDiscardIfDirty()) return;
    const reqId = ++openRequestIdRef.current;
    setLoadingSampleId(null);
    setCreatingDoc(true);
    setErrorMsg(null);
    try {
      const opened = await orbClient.createBlankDocument('Untitled');
      if (openRequestIdRef.current !== reqId) return;
      hydrateOpened(opened, 'Untitled.docx', null, { isNewBlank: true });
    } catch (err) {
      if (openRequestIdRef.current !== reqId) return;
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      if (openRequestIdRef.current === reqId) {
        setCreatingDoc(false);
      }
    }
  }, [confirmDiscardIfDirty, hydrateOpened]);

  const openBytes = useCallback(
    async (bytes: Uint8Array, name: string, existingReqId?: number) => {
      const reqId = existingReqId ?? ++openRequestIdRef.current;
      setErrorMsg(null);
      try {
        const opened = await orbClient.openDocument(bytes, name, trustedRootsPem);
        if (openRequestIdRef.current !== reqId) return;
        hydrateOpened(opened, name, bytes);
      } catch (err) {
        if (openRequestIdRef.current !== reqId) return;
        setErrorMsg(err instanceof Error ? err.message : String(err));
      }
    },
    [hydrateOpened, trustedRootsPem],
  );

  const handleFileSelected = async (file: File) => {
    if (!confirmDiscardIfDirty()) return;
    const reqId = ++openRequestIdRef.current;
    setCreatingDoc(false);
    setLoadingSampleId(null);
    setErrorMsg(null);
    try {
      const buffer = await file.arrayBuffer();
      if (openRequestIdRef.current !== reqId) return;
      await openBytes(new Uint8Array(buffer), file.name, reqId);
    } catch (err) {
      if (openRequestIdRef.current !== reqId) return;
      setErrorMsg(err instanceof Error ? err.message : String(err));
    }
  };

  const handleLoadSample = async (sampleId: string) => {
    if (!confirmDiscardIfDirty()) return;
    const reqId = ++openRequestIdRef.current;
    setCreatingDoc(false);
    setLoadingSampleId(sampleId);
    setErrorMsg(null);
    try {
      const sample = await orbClient.generateSample(sampleId);
      if (openRequestIdRef.current !== reqId) return;
      await openBytes(sample.bytes, sample.filename, reqId);
    } catch (err) {
      if (openRequestIdRef.current !== reqId) return;
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      if (openRequestIdRef.current === reqId) {
        setLoadingSampleId(null);
      }
    }
  };

  const handleGoHome = useCallback(() => {
    if (!confirmDiscardIfDirty()) return;
    openRequestIdRef.current += 1;
    clearMarkdownDebounce();
    editorRef.current?.discardPendingEdits();
    exportRequestIdRef.current += 1;
    exportBusyRef.current = false;
    setExportBusy(false);
    replaceRequestIdRef.current += 1;
    replaceBusyRef.current = false;
    setReplaceBusy(false);
    reverifyRequestIdRef.current += 1;
    pdfEditRevRef.current = 0;
    pdfFieldEditRevsRef.current.clear();
    setCreatingDoc(false);
    setLoadingSampleId(null);
    docSessionIdRef.current += 1;
    setDocSessionId(docSessionIdRef.current);

    setDoc(null);
    docRef.current = null;
    filenameRef.current = null;
    setFilename(null);
    rawBytesRef.current = null;
    setRawBytes(null);
    setErrorMsg(null);
    setStatusNotice(null);
    setDirtyDoc(false);
    resetHistory();
    resetPdfFormHistory();
    pdfInitialFormValuesRef.current = {};
    pdfFormValuesRef.current = {};
    setPdfFormValues({});
    setPdfActiveFieldName(null);
    setFocusFieldRequest(null);
    setFindOpen(false);
    setFindQuery('');
    setFindCaseSensitive(false);
    setFindMatchCount(0);
    setFindActiveIndex(0);
    setLinkOpen(false);
    setPdfDirtyFields(new Set());
  }, [clearMarkdownDebounce, confirmDiscardIfDirty, resetHistory, resetPdfFormHistory]);

  const handleMarkdownChange = (next: string) => {
    setMarkdownDraft(next);
    setDirtyDoc(true);
    clearMarkdownDebounce();
    const sessionId = docSessionIdRef.current;
    const currentName = filename ?? undefined;
    mdDebounceRef.current = window.setTimeout(async () => {
      mdDebounceRef.current = null;
      if (docSessionIdRef.current !== sessionId) return;
      try {
        const ir = await orbClient.parseMarkdownLive(next, currentName);
        if (docSessionIdRef.current !== sessionId) return;
        setDoc((prev) =>
          prev?.kind === 'markdown' ? { kind: 'markdown', ir, rawMarkdown: next } : prev,
        );
      } catch {
        // Ignore transient parse error while typing
      }
    }, 90);
  };

  const enqueueWordOps = useCallback((ops: EditOperation[], options?: EnqueueWordOpsOptions) => {
    if (ops.length === 0) return;
    const sessionId = docSessionIdRef.current;

    editQueueRef.current = editQueueRef.current.then(async () => {
      if (docSessionIdRef.current !== sessionId) return;
      const current = docRef.current;
      if (!current || current.kind !== 'word') return;
      const beforeIr = current.ir;
      const beforeFilename = filenameRef.current;
      try {
        let nextIr = beforeIr;
        for (const op of ops) {
          nextIr = await orbClient.applyIrEdit(nextIr, op);
          if (docSessionIdRef.current !== sessionId) return;
        }
        if (options?.skipIfUnchanged) {
          const changed = JSON.stringify(beforeIr.blocks) !== JSON.stringify(nextIr.blocks);
          if (!changed) {
            options.onResult?.(false);
            return;
          }
        }
        if (
          options?.skipIfRenameNoop &&
          options.afterFilename === beforeFilename &&
          nextIr.title === beforeIr.title
        ) {
          return;
        }
        const nextDoc: OpenedDocument = { ...current, ir: nextIr };
        docRef.current = nextDoc;
        setDoc(nextDoc);
        if (options?.afterFilename !== undefined && options.afterFilename !== beforeFilename) {
          filenameRef.current = options.afterFilename;
          setFilename(options.afterFilename);
        }

        const nextUndo = [
          ...undoStackRef.current.slice(-(MAX_UNDO_DEPTH - 1)),
          { ir: beforeIr, filename: beforeFilename },
        ];
        undoStackRef.current = nextUndo;
        redoStackRef.current = [];
        setUndoStack(nextUndo);
        setRedoStack([]);
        setDirtyDoc(true);

        if (options?.syncDom) {
          setExternalSyncRev((r) => r + 1);
        }
        options?.onResult?.(true);
      } catch (err) {
        if (docSessionIdRef.current !== sessionId) return;
        setErrorMsg(err instanceof Error ? err.message : String(err));
        setExternalSyncRev((r) => r + 1);
      }
    });
  }, []);

  const handleApplyWordEdit = useCallback(
    (op: EditOperation, options?: { syncDom?: boolean }) => {
      enqueueWordOps([op], options);
    },
    [enqueueWordOps],
  );

  const handleLiveDirty = useCallback(() => {
    setDirtyDoc(true);
  }, []);

  // Serialize Undo and Redo through editQueueRef so flushed pending edits always resolve first
  const handleUndo = useCallback(() => {
    editorRef.current?.flushPendingEdits();
    const sessionId = docSessionIdRef.current;
    editQueueRef.current = editQueueRef.current.then(() => {
      if (docSessionIdRef.current !== sessionId) return;
      const current = docRef.current;
      const stack = undoStackRef.current;
      if (!current || current.kind !== 'word' || stack.length === 0) return;

      const prevEntry = stack[stack.length - 1];
      const nextUndo = stack.slice(0, -1);
      const nextRedo = [
        ...redoStackRef.current.slice(-(MAX_UNDO_DEPTH - 1)),
        { ir: current.ir, filename: filenameRef.current },
      ];
      undoStackRef.current = nextUndo;
      redoStackRef.current = nextRedo;
      setUndoStack(nextUndo);
      setRedoStack(nextRedo);

      const nextDoc: OpenedDocument = { ...current, ir: prevEntry.ir };
      docRef.current = nextDoc;
      setDoc(nextDoc);
      if (prevEntry.filename !== filenameRef.current) {
        filenameRef.current = prevEntry.filename;
        setFilename(prevEntry.filename);
      }
      setDirtyDoc(true);
      setExternalSyncRev((r) => r + 1);
    });
  }, []);

  const handleRedo = useCallback(() => {
    editorRef.current?.flushPendingEdits();
    const sessionId = docSessionIdRef.current;
    editQueueRef.current = editQueueRef.current.then(() => {
      if (docSessionIdRef.current !== sessionId) return;
      const current = docRef.current;
      const stack = redoStackRef.current;
      if (!current || current.kind !== 'word' || stack.length === 0) return;

      const nextEntry = stack[stack.length - 1];
      const nextRedo = stack.slice(0, -1);
      const nextUndo = [
        ...undoStackRef.current.slice(-(MAX_UNDO_DEPTH - 1)),
        { ir: current.ir, filename: filenameRef.current },
      ];
      undoStackRef.current = nextUndo;
      redoStackRef.current = nextRedo;
      setUndoStack(nextUndo);
      setRedoStack(nextRedo);

      const nextDoc: OpenedDocument = { ...current, ir: nextEntry.ir };
      docRef.current = nextDoc;
      setDoc(nextDoc);
      if (nextEntry.filename !== filenameRef.current) {
        filenameRef.current = nextEntry.filename;
        setFilename(nextEntry.filename);
      }
      setDirtyDoc(true);
      setExternalSyncRev((r) => r + 1);
    });
  }, []);

  const handleRenameDocument = useCallback(
    (nextName: string) => {
      const cleaned = nextName.trim();
      if (!cleaned) return;
      const hasKnownExt = /\.(docx|doc|md|markdown)$/i.test(cleaned);
      const withExt = hasKnownExt ? cleaned : `${cleaned}.docx`;
      const baseTitle = withExt.replace(/\.(docx|doc|md|markdown)$/i, '');
      if (docRef.current?.kind === 'word') {
        editorRef.current?.flushPendingEdits();
        enqueueWordOps([{ op: 'setTitle', title: baseTitle }], {
          afterFilename: withExt,
          skipIfRenameNoop: true,
        });
      } else if (withExt !== filenameRef.current) {
        filenameRef.current = withExt;
        setFilename(withExt);
      }
    },
    [enqueueWordOps],
  );

  const handleInsertImageFile = async (file: File) => {
    if (!docRef.current || docRef.current.kind !== 'word') return;
    if (!file.type.startsWith('image/')) {
      setErrorMsg('Please select a valid image file (PNG, JPEG, GIF, SVG, or WebP).');
      return;
    }
    const sessionId = docSessionIdRef.current;
    editorRef.current?.flushPendingEdits();
    try {
      const dataBase64 = await fileToBase64(file);
      if (docSessionIdRef.current !== sessionId) return;
      const current = docRef.current;
      if (!current || current.kind !== 'word') return;

      const assetId = makeBlockUid('asset');
      const imgBlockId = makeBlockUid('img');
      const afterBlockId =
        editorRef.current?.getTopLevelBlockId() ??
        current.ir.blocks[current.ir.blocks.length - 1]?.id ??
        null;
      const lastBlockId = current.ir.blocks[current.ir.blocks.length - 1]?.id ?? null;

      const ops: EditOperation[] = [
        {
          op: 'addAsset',
          asset: {
            id: assetId,
            mimeType: file.type,
            dataBase64,
            filename: file.name,
          },
        },
        {
          op: 'insertBlockAfter',
          afterBlockId,
          block: {
            id: imgBlockId,
            type: 'image',
            assetId,
            alt: file.name.replace(/\.[^.]+$/, ''),
            caption: null,
          },
        },
      ];

      if (afterBlockId === null || afterBlockId === lastBlockId) {
        ops.push({
          op: 'insertBlockAfter',
          afterBlockId: imgBlockId,
          block: {
            id: makeBlockUid('p'),
            type: 'paragraph',
            runs: [],
            align: 'left',
            indentLevel: 0,
          },
        });
      }

      enqueueWordOps(ops);
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    }
  };

  const handleInsertSpecialBlock = useCallback(
    (kind: 'codeBlock' | 'blockQuote' | 'horizontalRule' | 'pageBreak' | 'footnote') => {
      const id = makeBlockUid(kind);
      let block: Block;
      switch (kind) {
        case 'codeBlock':
          block = { id, type: 'codeBlock', language: null, code: '' };
          break;
        case 'blockQuote':
          block = {
            id,
            type: 'blockQuote',
            blocks: [
              {
                id: `${id}-q0`,
                type: 'paragraph',
                runs: [],
                align: 'left',
                indentLevel: 0,
              },
            ],
          };
          break;
        case 'horizontalRule':
          block = { id, type: 'horizontalRule' };
          break;
        case 'pageBreak':
          block = { id, type: 'pageBreak' };
          break;
        case 'footnote': {
          const existingCount =
            docRef.current?.kind === 'word'
              ? docRef.current.ir.blocks.filter((b) => b.type === 'footnote').length
              : 0;
          block = {
            id,
            type: 'footnote',
            label: String(existingCount + 1),
            blocks: [
              {
                id: `${id}-p0`,
                type: 'paragraph',
                runs: [{ text: 'Footnote text', style: {} }],
                align: 'left',
                indentLevel: 0,
              },
            ],
          };
          break;
        }
      }
      editorRef.current?.insertBlockAfterActive(
        block,
        kind === 'blockQuote' || kind === 'footnote',
      );
    },
    [],
  );

  const handleFindQueryChange = useCallback((q: string) => {
    setFindQuery(q);
    setFindActiveIndex(0);
  }, []);

  const handleFindStep = useCallback(
    (delta: 1 | -1) => {
      if (findMatchCount === 0) return;
      setFindActiveIndex((prev) => (prev + delta + findMatchCount) % findMatchCount);
    },
    [findMatchCount],
  );

  const handleReplaceCurrent = useCallback(
    (find: string, replace: string, caseSensitive: boolean) => {
      if (!wordEditMode || !find || replaceBusyRef.current) return;
      editorRef.current?.flushPendingEdits();
      const reqId = ++replaceRequestIdRef.current;
      replaceBusyRef.current = true;
      setReplaceBusy(true);
      const sessionId = docSessionIdRef.current;

      editQueueRef.current = editQueueRef.current
        .then(async () => {
          if (docSessionIdRef.current !== sessionId || replaceRequestIdRef.current !== reqId) return;
          const current = docRef.current;
          if (!current || current.kind !== 'word') return;
          const beforeIr = current.ir;
          const beforeFilename = filenameRef.current;
          const computed = computeReplaceCurrentOp(
            beforeIr.blocks,
            find,
            replace,
            caseSensitive,
            findActiveIndexRef.current,
          );
          if (!computed) {
            setStatusNotice(`No matches found for "${find}".`);
            return;
          }
          try {
            const nextIr = await orbClient.applyIrEdit(beforeIr, computed.op);
            if (docSessionIdRef.current !== sessionId) return;
            const nextDoc: OpenedDocument = { ...current, ir: nextIr };
            docRef.current = nextDoc;
            setDoc(nextDoc);

            const nextUndo = [
              ...undoStackRef.current.slice(-(MAX_UNDO_DEPTH - 1)),
              { ir: beforeIr, filename: beforeFilename },
            ];
            undoStackRef.current = nextUndo;
            redoStackRef.current = [];
            setUndoStack(nextUndo);
            setRedoStack([]);
            setDirtyDoc(true);
            setExternalSyncRev((r) => r + 1);
            findActiveIndexRef.current = computed.nextIndex;
            setFindActiveIndex(computed.nextIndex);
          } catch (err) {
            if (docSessionIdRef.current !== sessionId) return;
            setErrorMsg(err instanceof Error ? err.message : String(err));
            setExternalSyncRev((r) => r + 1);
          }
        })
        .finally(() => {
          if (replaceRequestIdRef.current === reqId) {
            replaceBusyRef.current = false;
            setReplaceBusy(false);
          }
        });
    },
    [wordEditMode],
  );

  const handleReplaceAll = useCallback(
    (find: string, replace: string, caseSensitive: boolean) => {
      if (!wordEditMode || !find) return;
      editorRef.current?.flushPendingEdits();
      enqueueWordOps([{ op: 'replaceAllText', find, replace, caseSensitive }], {
        syncDom: true,
        skipIfUnchanged: true,
        onResult: (changed) => {
          if (changed) {
            setStatusNotice(`Replaced occurrences of "${find}" with "${replace}".`);
          } else {
            setStatusNotice(`No matches found for "${find}".`);
          }
        },
      });
    },
    [enqueueWordOps, wordEditMode],
  );

  const applyPdfEditSnapshot = useCallback(
    (
      nextValues: Record<string, FormFieldValue>,
      nextOverlays: PdfOverlay[],
      recordUndo: boolean,
      coalesceKey?: string,
    ) => {
      const prevValues = pdfFormValuesRef.current;
      const prevOverlays = pdfOverlaysRef.current;
      if (recordUndo) {
        const now = Date.now();
        const last = pdfLastEditMetaRef.current;
        const shouldCoalesce =
          coalesceKey !== undefined &&
          last !== null &&
          last.fieldName === coalesceKey &&
          now - last.timestamp < 650 &&
          pdfUndoStackRef.current.length > 0;

        if (!shouldCoalesce) {
          const nextUndo = [
            ...pdfUndoStackRef.current.slice(-(MAX_UNDO_DEPTH - 1)),
            {
              values: cloneFormValuesMap(prevValues),
              overlays: cloneOverlays(prevOverlays),
            },
          ];
          pdfUndoStackRef.current = nextUndo;
          setPdfUndoDepth(nextUndo.length);
        }
        pdfRedoStackRef.current = [];
        setPdfRedoDepth(0);
        pdfLastEditMetaRef.current = coalesceKey
          ? { fieldName: coalesceKey, timestamp: now }
          : null;
      }

      pdfEditRevRef.current += 1;
      const rev = pdfEditRevRef.current;
      for (const fieldName of Object.keys(nextValues)) {
        if (!formValuesEqual(prevValues[fieldName], nextValues[fieldName])) {
          pdfFieldEditRevsRef.current.set(fieldName, rev);
        }
      }
      if (!overlaysEqual(prevOverlays, nextOverlays)) {
        pdfOverlaysEditRevRef.current = rev;
      }

      pdfFormValuesRef.current = nextValues;
      setPdfFormValues(nextValues);
      setPdfDirtyFields(computeDirtyFields(pdfInitialFormValuesRef.current, nextValues));

      const clonedOverlays = cloneOverlays(nextOverlays);
      pdfOverlaysRef.current = clonedOverlays;
      setPdfOverlays(clonedOverlays);
      setPdfOverlaysDirty(!overlaysEqual(pdfInitialOverlaysRef.current, clonedOverlays));

      const selectedId = pdfSelectedOverlayIdRef.current;
      if (selectedId && !clonedOverlays.some((ov) => ov.id === selectedId)) {
        pdfSelectedOverlayIdRef.current = null;
        setPdfSelectedOverlayId(null);
      }
    },
    [],
  );

  const handlePdfFieldChange = useCallback(
    (fieldName: string, value: FormFieldValue) => {
      const prev = pdfFormValuesRef.current;
      if (formValuesEqual(prev[fieldName], value)) return;
      const next = { ...prev, [fieldName]: cloneFormValue(value) };
      const coalesceKey = value.kind === 'text' ? `field:${fieldName}` : undefined;
      applyPdfEditSnapshot(next, pdfOverlaysRef.current, true, coalesceKey);
    },
    [applyPdfEditSnapshot],
  );

  const handleOverlayDefaultStyleChange = useCallback((patch: Partial<OverlayDefaultStyle>) => {
    setPdfOverlayDefaultStyle((prev) => ({ ...prev, ...patch }));
  }, []);

  const handleAddPdfOverlay = useCallback(
    (overlay: PdfOverlay) => {
      const nextOverlays = [...pdfOverlaysRef.current, overlay];
      applyPdfEditSnapshot(pdfFormValuesRef.current, nextOverlays, true);
      pdfSelectedOverlayIdRef.current = overlay.id;
      setPdfSelectedOverlayId(overlay.id);
    },
    [applyPdfEditSnapshot],
  );

  const handleUpdatePdfOverlay = useCallback(
    (
      id: string,
      patch: Partial<PdfOverlay>,
      options?: { recordHistory?: boolean; coalesceKey?: string },
    ) => {
      const prevOverlays = pdfOverlaysRef.current;
      let changed = false;
      const currentDoc = docRef.current;
      const pages = currentDoc?.kind === 'pdf' ? currentDoc.inspection.pages : [];

      const nextOverlays = prevOverlays.map((ov) => {
        if (ov.id !== id) return ov;
        changed = true;
        let nextRect = patch.rect ?? ov.rect;
        if (
          patch.fontSize !== undefined &&
          patch.rect === undefined &&
          (ov.kind === 'checkmark' || ov.kind === 'cross' || ov.kind === 'dot')
        ) {
          const page = pages[ov.pageIndex];
          if (page) {
            nextRect = scaleMarkOverlayRect(ov, patch.fontSize, page);
          }
        }
        return {
          ...ov,
          ...patch,
          rect: [nextRect[0], nextRect[1], nextRect[2], nextRect[3]] as [
            number,
            number,
            number,
            number,
          ],
        };
      });

      if (!changed || overlaysEqual(prevOverlays, nextOverlays)) return;
      applyPdfEditSnapshot(
        pdfFormValuesRef.current,
        nextOverlays,
        options?.recordHistory ?? true,
        options?.coalesceKey,
      );
    },
    [applyPdfEditSnapshot],
  );

  const handleDeletePdfOverlay = useCallback(
    (id: string) => {
      const prevOverlays = pdfOverlaysRef.current;
      const nextOverlays = prevOverlays.filter((ov) => ov.id !== id);
      if (nextOverlays.length === prevOverlays.length) return;
      applyPdfEditSnapshot(pdfFormValuesRef.current, nextOverlays, true);
    },
    [applyPdfEditSnapshot],
  );

  const handleDuplicatePdfOverlay = useCallback(
    (id: string) => {
      const source = pdfOverlaysRef.current.find((ov) => ov.id === id);
      if (!source) return;
      const currentDoc = docRef.current;
      const page =
        currentDoc?.kind === 'pdf' ? currentDoc.inspection.pages[source.pageIndex] : undefined;
      const nextRect: [number, number, number, number] = page
        ? nudgeOverlayRect(source, 12, 12, page)
        : [
            source.rect[0] + 12,
            source.rect[1] - 12,
            source.rect[2] + 12,
            source.rect[3] - 12,
          ];
      const duplicate: PdfOverlay = {
        ...source,
        id: makeOverlayId(),
        rect: nextRect,
      };
      const nextOverlays = [...pdfOverlaysRef.current, duplicate];
      applyPdfEditSnapshot(pdfFormValuesRef.current, nextOverlays, true);
      pdfSelectedOverlayIdRef.current = duplicate.id;
      setPdfSelectedOverlayId(duplicate.id);
    },
    [applyPdfEditSnapshot],
  );

  const handleFocusPdfOverlay = useCallback((overlayId: string, pageIndex: number) => {
    pdfSelectedOverlayIdRef.current = overlayId;
    setPdfSelectedOverlayId(overlayId);
    setCurrentPage(pageIndex);
    setFocusFieldRequest({
      fieldId: overlayId,
      pageIndex,
      nonce: Date.now(),
      kind: 'overlay',
    });
  }, []);

  const handlePdfUndo = useCallback(() => {
    const stack = pdfUndoStackRef.current;
    if (stack.length === 0) return;
    const prevSnapshot = stack[stack.length - 1];
    const nextUndo = stack.slice(0, -1);
    const nextRedo = [
      ...pdfRedoStackRef.current.slice(-(MAX_UNDO_DEPTH - 1)),
      {
        values: cloneFormValuesMap(pdfFormValuesRef.current),
        overlays: cloneOverlays(pdfOverlaysRef.current),
      },
    ];
    pdfUndoStackRef.current = nextUndo;
    pdfRedoStackRef.current = nextRedo;
    pdfLastEditMetaRef.current = null;
    setPdfUndoDepth(nextUndo.length);
    setPdfRedoDepth(nextRedo.length);
    applyPdfEditSnapshot(prevSnapshot.values, prevSnapshot.overlays, false);
  }, [applyPdfEditSnapshot]);

  const handlePdfRedo = useCallback(() => {
    const stack = pdfRedoStackRef.current;
    if (stack.length === 0) return;
    const nextSnapshot = stack[stack.length - 1];
    const nextRedo = stack.slice(0, -1);
    const nextUndo = [
      ...pdfUndoStackRef.current.slice(-(MAX_UNDO_DEPTH - 1)),
      {
        values: cloneFormValuesMap(pdfFormValuesRef.current),
        overlays: cloneOverlays(pdfOverlaysRef.current),
      },
    ];
    pdfUndoStackRef.current = nextUndo;
    pdfRedoStackRef.current = nextRedo;
    pdfLastEditMetaRef.current = null;
    setPdfUndoDepth(nextUndo.length);
    setPdfRedoDepth(nextRedo.length);
    applyPdfEditSnapshot(nextSnapshot.values, nextSnapshot.overlays, false);
  }, [applyPdfEditSnapshot]);

  const handleRevertPdfField = useCallback(
    (fieldName: string) => {
      const baseVal = pdfInitialFormValuesRef.current[fieldName];
      if (!baseVal) return;
      const next = {
        ...pdfFormValuesRef.current,
        [fieldName]: cloneFormValue(baseVal),
      };
      applyPdfEditSnapshot(next, pdfOverlaysRef.current, true);
    },
    [applyPdfEditSnapshot],
  );

  const handleResetPdfForms = useCallback(() => {
    if (docRef.current?.kind !== 'pdf') return;
    const restoredForms = cloneFormValuesMap(pdfInitialFormValuesRef.current);
    const restoredOverlays = cloneOverlays(pdfInitialOverlaysRef.current);
    pdfSelectedOverlayIdRef.current = null;
    setPdfSelectedOverlayId(null);
    applyPdfEditSnapshot(restoredForms, restoredOverlays, true);
  }, [applyPdfEditSnapshot]);

  const handleFocusPdfField = useCallback((fieldId: string, pageIndex: number) => {
    setCurrentPage(pageIndex);
    setFocusFieldRequest({ fieldId, pageIndex, nonce: Date.now(), kind: 'field' });
  }, []);

  const handleExportPdf = useCallback(
    async (exportMode: PdfExportMode = 'incremental') => {
      const currentDoc = docRef.current;
      const bytes = rawBytesRef.current;
      if (!currentDoc || currentDoc.kind !== 'pdf' || !bytes || exportBusyRef.current) return;

      if (exportMode === 'flattened' && currentDoc.inspection.hasSignatures) {
        const proceed = window.confirm(
          'Exporting a flattened PDF bakes form values and overlays directly into the pages and removes interactive form fields and digital signature verification metadata. Continue?',
        );
        if (!proceed) return;
      }

      const sessionId = docSessionIdRef.current;
      const reqId = ++exportRequestIdRef.current;
      const editRevAtStart = pdfEditRevRef.current;
      const exportFilename = filenameRef.current;
      const currentValues = pdfFormValuesRef.current;
      const currentOverlays = cloneOverlays(pdfOverlaysRef.current);
      const dirtyNow = computeDirtyFields(pdfInitialFormValuesRef.current, currentValues);
      const overlaysDirtyNow = !overlaysEqual(pdfInitialOverlaysRef.current, currentOverlays);

      exportBusyRef.current = true;
      setExportBusy(true);
      setErrorMsg(null);
      try {
        const updates: FormFieldUpdate[] = Array.from(dirtyNow).map((fieldName) => ({
          fieldName,
          value: currentValues[fieldName] ?? { kind: 'none' },
        }));

        if (exportMode === 'flattened') {
          const flattened = await orbClient.exportPdfEdits(
            bytes,
            updates,
            currentOverlays,
            'flattened',
          );
          if (docSessionIdRef.current !== sessionId || exportRequestIdRef.current !== reqId) return;
          const outName = buildPdfExportFilename(exportFilename, 'flattened');
          triggerBlobDownload(new Uint8Array(flattened), outName, 'application/pdf');
          setStatusNotice(
            `Exported finalized flattened PDF: ${outName} (fields and overlays baked into pages).`,
          );
          return;
        }

        const hasChanges = updates.length > 0 || overlaysDirtyNow;
        const exported = hasChanges
          ? await orbClient.exportPdfEdits(bytes, updates, currentOverlays, 'incremental')
          : bytes;
        if (docSessionIdRef.current !== sessionId || exportRequestIdRef.current !== reqId) return;
        const outName = buildPdfExportFilename(exportFilename, 'incremental');
        triggerBlobDownload(new Uint8Array(exported), outName, 'application/pdf');

        if (hasChanges) {
          rawBytesRef.current = exported;
          setRawBytes(exported);
          filenameRef.current = outName;
          setFilename(outName);
          const revId = ++reverifyRequestIdRef.current;
          const inspected = await orbClient.reverifyPdf(
            exported,
            outName,
            trustedRootsPemRef.current,
          );
          if (docSessionIdRef.current !== sessionId || exportRequestIdRef.current !== reqId) return;
          if (reverifyRequestIdRef.current === revId) {
            const nextDoc: OpenedDocument = { kind: 'pdf', inspection: inspected };
            docRef.current = nextDoc;
            setDoc(nextDoc);
          }

          const baseForms = buildInitialInspectionFormValues(inspected);
          const baseOverlays = cloneOverlays(inspected.overlays ?? []);
          pdfInitialFormValuesRef.current = cloneFormValuesMap(baseForms);
          pdfInitialOverlaysRef.current = cloneOverlays(baseOverlays);

          if (pdfEditRevRef.current === editRevAtStart) {
            pdfFieldEditRevsRef.current.clear();
            pdfFormValuesRef.current = baseForms;
            setPdfFormValues(baseForms);
            setPdfDirtyFields(new Set());

            pdfOverlaysRef.current = baseOverlays;
            setPdfOverlays(baseOverlays);
            setPdfOverlaysDirty(false);
            if (
              pdfSelectedOverlayIdRef.current &&
              !baseOverlays.some((ov) => ov.id === pdfSelectedOverlayIdRef.current)
            ) {
              pdfSelectedOverlayIdRef.current = null;
              setPdfSelectedOverlayId(null);
            }
            resetPdfFormHistory();
          } else {
            // Preserve any form or overlay edits made while export/re-verification was in flight
            const newerFields = new Set<string>();
            for (const [fieldName, rev] of pdfFieldEditRevsRef.current.entries()) {
              if (rev > editRevAtStart) {
                newerFields.add(fieldName);
              } else {
                pdfFieldEditRevsRef.current.delete(fieldName);
              }
            }
            const mergedForms = cloneFormValuesMap(baseForms);
            const latestForms = pdfFormValuesRef.current;
            for (const fieldName of newerFields) {
              if (fieldName in latestForms) {
                mergedForms[fieldName] = cloneFormValue(latestForms[fieldName]);
              }
            }
            pdfFormValuesRef.current = mergedForms;
            setPdfFormValues(mergedForms);
            setPdfDirtyFields(computeDirtyFields(baseForms, mergedForms));

            const mergedOverlays =
              pdfOverlaysEditRevRef.current > editRevAtStart
                ? cloneOverlays(pdfOverlaysRef.current)
                : baseOverlays;
            pdfOverlaysRef.current = mergedOverlays;
            setPdfOverlays(mergedOverlays);
            setPdfOverlaysDirty(!overlaysEqual(baseOverlays, mergedOverlays));
          }

          const parts: string[] = [];
          if (updates.length > 0) parts.push(`${updates.length} field(s)`);
          if (overlaysDirtyNow) parts.push(`${currentOverlays.length} overlay(s)`);
          setStatusNotice(
            `Exported ${outName} via PDF incremental update (${parts.join(' and ')} saved).`,
          );
        } else {
          setStatusNotice(`Exported ${outName}`);
        }
      } catch (err) {
        if (docSessionIdRef.current !== sessionId || exportRequestIdRef.current !== reqId) return;
        setErrorMsg(err instanceof Error ? err.message : String(err));
      } finally {
        if (exportRequestIdRef.current === reqId) {
          exportBusyRef.current = false;
          setExportBusy(false);
        }
      }
    },
    [resetPdfFormHistory],
  );

  const handleExportMarkdown = useCallback(async () => {
    if (exportBusyRef.current) return;
    const sessionId = docSessionIdRef.current;
    const reqId = ++exportRequestIdRef.current;
    exportBusyRef.current = true;
    setExportBusy(true);
    try {
      editorRef.current?.flushPendingEdits();
      await editQueueRef.current;
      if (docSessionIdRef.current !== sessionId || exportRequestIdRef.current !== reqId) return;
      const current = docRef.current;
      if (!current || current.kind === 'pdf') return;
      const exportedIr = current.kind === 'word' ? current.ir : null;
      const exportedDraft = current.kind === 'markdown' ? markdownDraftRef.current : null;
      const outName = filenameRef.current
        ? replaceExtension(filenameRef.current, 'md')
        : 'Untitled.md';
      const md =
        exportedDraft !== null
          ? exportedDraft
          : await orbClient.exportIrToMarkdown(current.ir);
      if (docSessionIdRef.current !== sessionId || exportRequestIdRef.current !== reqId) return;
      triggerBlobDownload(md, outName, 'text/markdown;charset=utf-8');
      const unchanged =
        !editorRef.current?.hasPendingEdits() &&
        ((exportedIr !== null && docRef.current?.kind === 'word' && docRef.current.ir === exportedIr) ||
          (exportedDraft !== null &&
            docRef.current?.kind === 'markdown' &&
            markdownDraftRef.current === exportedDraft));
      if (unchanged) {
        setDirtyDoc(false);
      }
      setStatusNotice(`Exported ${outName}`);
    } catch (err) {
      if (docSessionIdRef.current !== sessionId || exportRequestIdRef.current !== reqId) return;
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      if (exportRequestIdRef.current === reqId) {
        exportBusyRef.current = false;
        setExportBusy(false);
      }
    }
  }, []);

  const handleExportDocx = useCallback(async () => {
    if (exportBusyRef.current) return;
    const sessionId = docSessionIdRef.current;
    const reqId = ++exportRequestIdRef.current;
    exportBusyRef.current = true;
    setExportBusy(true);
    try {
      editorRef.current?.flushPendingEdits();
      await editQueueRef.current;
      if (docSessionIdRef.current !== sessionId || exportRequestIdRef.current !== reqId) return;
      const current = docRef.current;
      if (!current || current.kind === 'pdf') return;
      const exportedIr = current.kind === 'word' ? current.ir : null;
      const exportedDraft = current.kind === 'markdown' ? markdownDraftRef.current : null;
      const currentName = filenameRef.current;
      const outName = currentName ? replaceExtension(currentName, 'docx') : 'Untitled.docx';
      const ir =
        exportedDraft !== null
          ? await orbClient.parseMarkdownLive(exportedDraft, currentName ?? undefined)
          : current.ir;
      if (docSessionIdRef.current !== sessionId || exportRequestIdRef.current !== reqId) return;
      const bytes = await orbClient.exportIrToDocx(ir);
      if (docSessionIdRef.current !== sessionId || exportRequestIdRef.current !== reqId) return;
      triggerBlobDownload(
        new Uint8Array(bytes),
        outName,
        'application/vnd.openxmlformats-officedocument.wordprocessingml.document',
      );
      const unchanged =
        !editorRef.current?.hasPendingEdits() &&
        ((exportedIr !== null && docRef.current?.kind === 'word' && docRef.current.ir === exportedIr) ||
          (exportedDraft !== null &&
            docRef.current?.kind === 'markdown' &&
            markdownDraftRef.current === exportedDraft));
      if (unchanged) {
        setDirtyDoc(false);
      }
      setStatusNotice(`Exported clean OOXML archive: ${outName}`);
    } catch (err) {
      if (docSessionIdRef.current !== sessionId || exportRequestIdRef.current !== reqId) return;
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      if (exportRequestIdRef.current === reqId) {
        exportBusyRef.current = false;
        setExportBusy(false);
      }
    }
  }, []);

  // Global keyboard shortcuts (Ctrl/Cmd+N, O, S, P, F, H, Z, Y + PDF overlay Esc/Delete/Arrows)
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const mod = e.metaKey || e.ctrlKey;
      const target = e.target as HTMLElement | null;
      const inEditable =
        target?.tagName === 'INPUT' ||
        target?.tagName === 'TEXTAREA' ||
        target?.tagName === 'SELECT' ||
        Boolean(target?.isContentEditable);

      // Non-modifier shortcuts for PDF Fill & Overlay
      if (!mod && !e.altKey && docRef.current?.kind === 'pdf') {
        if (e.key === 'Escape') {
          const hadTool = pdfActiveOverlayToolRef.current !== 'select';
          const hadSel = pdfSelectedOverlayIdRef.current !== null;
          if (hadTool || hadSel) {
            e.preventDefault();
            if (target?.id?.startsWith('pdf-overlay-input-')) {
              target.blur();
            }
            setPdfActiveOverlayTool('select');
            setPdfSelectedOverlayId(null);
            return;
          }
        }

        const selectedId = pdfSelectedOverlayIdRef.current;
        if (selectedId && !inEditable) {
          if (e.key === 'Delete' || e.key === 'Backspace') {
            e.preventDefault();
            handleDeletePdfOverlay(selectedId);
            return;
          }
          if (
            e.key === 'ArrowUp' ||
            e.key === 'ArrowDown' ||
            e.key === 'ArrowLeft' ||
            e.key === 'ArrowRight'
          ) {
            const ov = pdfOverlaysRef.current.find((item) => item.id === selectedId);
            const page = ov ? docRef.current.inspection.pages[ov.pageIndex] : undefined;
            if (ov && page) {
              e.preventDefault();
              const step = e.shiftKey ? 5 : 1;
              const dx = e.key === 'ArrowLeft' ? -step : e.key === 'ArrowRight' ? step : 0;
              const dy = e.key === 'ArrowUp' ? -step : e.key === 'ArrowDown' ? step : 0;
              const nextRect = nudgeOverlayRect(ov, dx, dy, page);
              handleUpdatePdfOverlay(
                selectedId,
                { rect: nextRect },
                { recordHistory: true, coalesceKey: `overlay-nudge:${selectedId}` },
              );
              return;
            }
          }
        }
      }

      if (!mod || e.altKey) return;
      const key = e.key.toLowerCase();

      if (key === 'n') {
        e.preventDefault();
        void handleNewDocument();
        return;
      }
      if (key === 'o') {
        e.preventDefault();
        fileInputRef.current?.click();
        return;
      }
      if (key === 's' && docRef.current?.kind === 'word') {
        e.preventDefault();
        void handleExportDocx();
        return;
      }
      if (key === 's' && docRef.current?.kind === 'pdf') {
        e.preventDefault();
        void handleExportPdf('incremental');
        return;
      }
      if (key === 'p' && docRef.current?.kind === 'word') {
        e.preventDefault();
        window.print();
        return;
      }
      if ((key === 'f' || key === 'h') && docRef.current?.kind === 'word') {
        e.preventDefault();
        setFindOpen(true);
        setFindFocusTarget(key === 'h' ? 'replace' : 'find');
        setFindFocusNonce((n) => n + 1);
        return;
      }
      if (docRef.current?.kind === 'word' && wordEditMode) {
        const inPlainInput =
          target?.tagName === 'INPUT' || target?.tagName === 'TEXTAREA';
        if (!inPlainInput) {
          if (key === 'z' && !e.shiftKey) {
            e.preventDefault();
            handleUndo();
            return;
          }
          if ((key === 'z' && e.shiftKey) || key === 'y') {
            e.preventDefault();
            handleRedo();
            return;
          }
        }
      }
      if (docRef.current?.kind === 'pdf') {
        const inTextInput =
          target?.tagName === 'TEXTAREA' ||
          (target?.tagName === 'INPUT' &&
            !['checkbox', 'radio'].includes((target as HTMLInputElement).type));
        if (!inTextInput) {
          if (key === 'z' && !e.shiftKey) {
            e.preventDefault();
            handlePdfUndo();
            return;
          }
          if ((key === 'z' && e.shiftKey) || key === 'y') {
            e.preventDefault();
            handlePdfRedo();
            return;
          }
        }
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [
    handleDeletePdfOverlay,
    handleExportDocx,
    handleExportPdf,
    handleNewDocument,
    handlePdfRedo,
    handlePdfUndo,
    handleRedo,
    handleUndo,
    handleUpdatePdfOverlay,
    wordEditMode,
  ]);

  const reverifyWithRoots = async (nextRoots: string[]) => {
    trustedRootsPemRef.current = nextRoots;
    setTrustedRootsPem(nextRoots);
    const bytes = rawBytesRef.current;
    if (docRef.current?.kind === 'pdf' && bytes) {
      const sessionId = docSessionIdRef.current;
      const revId = ++reverifyRequestIdRef.current;
      try {
        const inspection = await orbClient.reverifyPdf(
          bytes,
          filenameRef.current ?? undefined,
          nextRoots,
        );
        if (docSessionIdRef.current !== sessionId || reverifyRequestIdRef.current !== revId) {
          return;
        }
        const updated: OpenedDocument = { kind: 'pdf', inspection };
        docRef.current = updated;
        setDoc(updated);
      } catch (err) {
        if (docSessionIdRef.current !== sessionId || reverifyRequestIdRef.current !== revId) {
          return;
        }
        setErrorMsg(err instanceof Error ? err.message : String(err));
      }
    }
  };

  const handleJumpToBlock = (blockId: string) => {
    const el = document.getElementById(blockId);
    if (el) {
      el.scrollIntoView({ behavior: 'smooth', block: 'start' });
    }
  };

  const handleJumpToPage = (pageIndex: number) => {
    setCurrentPage(pageIndex);
    setJumpToPageRequest({ page: pageIndex, nonce: Date.now() });
  };

  const handleDrop = async (e: React.DragEvent<HTMLDivElement>) => {
    e.preventDefault();
    setIsDragging(false);
    const file = e.dataTransfer.files?.[0];
    if (file) {
      await handleFileSelected(file);
    }
  };

  return (
    <div
      className={`orb-shell ${isDragging ? 'is-dragging' : ''}`}
      onDragOver={(e) => {
        e.preventDefault();
        if (!isDragging) setIsDragging(true);
      }}
      onDragLeave={(e) => {
        if (e.currentTarget.contains(e.relatedTarget as Node | null)) return;
        setIsDragging(false);
      }}
      onDrop={handleDrop}
    >
      <input
        ref={fileInputRef}
        id="orb-hidden-file-input"
        type="file"
        accept=".pdf,.docx,.doc,.md,.markdown,.txt"
        style={{ display: 'none' }}
        onChange={(e) => {
          const file = e.target.files?.[0];
          if (file) {
            void handleFileSelected(file);
          }
          e.target.value = '';
        }}
      />

      <input
        ref={imageInputRef}
        id="orb-hidden-image-input"
        type="file"
        accept="image/png,image/jpeg,image/gif,image/svg+xml,image/webp"
        style={{ display: 'none' }}
        onChange={(e) => {
          const file = e.target.files?.[0];
          if (file) {
            void handleInsertImageFile(file);
          }
          e.target.value = '';
        }}
      />

      {doc?.kind === 'word' ? (
        <EditorTopBar
          filename={filename ?? 'Untitled.docx'}
          ir={doc.ir}
          dirty={isDirty}
          editMode={wordEditMode}
          onEditModeChange={(next) => {
            setWordEditMode(next);
            if (!next) setLinkOpen(false);
          }}
          showFormattingBar={showFormattingBar}
          onToggleFormattingBar={() => setShowFormattingBar((v) => !v)}
          showOutline={showOutline}
          onToggleOutline={() => setShowOutline((v) => !v)}
          showInspector={showInspector}
          onToggleInspector={() => setShowInspector((v) => !v)}
          zoom={zoom}
          onZoomChange={setZoom}
          canUndo={undoStack.length > 0}
          canRedo={redoStack.length > 0}
          onUndo={handleUndo}
          onRedo={handleRedo}
          selection={editorSelection}
          exportBusy={exportBusy}
          replaceBusy={replaceBusy}
          findOpen={findOpen}
          findFocusNonce={findFocusNonce}
          findFocusTarget={findFocusTarget}
          findQuery={findQuery}
          findCaseSensitive={findCaseSensitive}
          findMatchCount={findMatchCount}
          findActiveIndex={findActiveIndex}
          onFindOpenChange={setFindOpen}
          onFindQueryChange={handleFindQueryChange}
          onFindCaseSensitiveChange={(cs) => {
            setFindCaseSensitive(cs);
            setFindActiveIndex(0);
          }}
          onFindStep={handleFindStep}
          onReplaceCurrent={handleReplaceCurrent}
          onReplaceAll={handleReplaceAll}
          linkOpen={linkOpen}
          onLinkOpenChange={setLinkOpen}
          onGoHome={handleGoHome}
          onNewDocument={() => void handleNewDocument()}
          onOpenFile={() => fileInputRef.current?.click()}
          onRenameDocument={handleRenameDocument}
          onExportDocx={() => void handleExportDocx()}
          onExportMarkdown={() => void handleExportMarkdown()}
          onPrint={() => window.print()}
          onClipboard={(cmd) => {
            void editorRef.current?.clipboardCommand(cmd).catch(() => {
              setStatusNotice('Clipboard access requires browser permission or keyboard shortcut.');
            });
          }}
          onSelectAll={() => editorRef.current?.selectAllContent()}
          onToggleInlineStyle={(flag) => editorRef.current?.toggleInlineStyle(flag)}
          onSetFontSize={(pt) => editorRef.current?.setFontSize(pt)}
          onApplyLink={(href, label) => editorRef.current?.applyLink(href, label)}
          onClearFormatting={() => editorRef.current?.clearFormatting()}
          onSetAlignment={(align) => editorRef.current?.setAlignment(align)}
          onChangeIndent={(delta) => editorRef.current?.changeIndent(delta)}
          onConvertBlock={(target) => editorRef.current?.convertActiveBlock(target)}
          onInsertImageClick={() => imageInputRef.current?.click()}
          onInsertTable={(rows, cols) => editorRef.current?.insertTable(rows, cols)}
          onInsertSpecialBlock={handleInsertSpecialBlock}
          onTableAction={(action) => {
            if (action === 'addRow') editorRef.current?.addTableRow();
            else if (action === 'deleteRow') editorRef.current?.deleteTableRow();
            else if (action === 'addCol') editorRef.current?.addTableColumn();
            else if (action === 'deleteCol') editorRef.current?.deleteTableColumn();
          }}
          onRestoreFocus={() => editorRef.current?.focusEditor()}
        />
      ) : (
        <Toolbar
          filename={filename}
          document={doc}
          dirty={isDirty}
          zoom={zoom}
          onZoomChange={setZoom}
          currentPage={currentPage}
          pageCount={doc?.kind === 'pdf' ? doc.inspection.pageCount : 0}
          onPageChange={handleJumpToPage}
          mdMode={mdMode}
          onMdModeChange={setMdMode}
          showOutline={showOutline}
          onToggleOutline={() => setShowOutline((v) => !v)}
          showInspector={showInspector}
          onToggleInspector={() => setShowInspector((v) => !v)}
          onNewDocumentClick={() => void handleNewDocument()}
          onOpenFileClick={() => fileInputRef.current?.click()}
          onGoHome={handleGoHome}
          onExportPdf={handleExportPdf}
          onExportMarkdown={handleExportMarkdown}
          onExportDocx={handleExportDocx}
          exportBusy={exportBusy}
        />
      )}

      {errorMsg && (
        <div className="orb-banner danger" role="alert">
          <span>{errorMsg}</span>
          <button type="button" className="orb-btn ghost" onClick={() => setErrorMsg(null)}>
            Dismiss
          </button>
        </div>
      )}

      {statusNotice && (
        <div className="orb-banner positive" role="status">
          <span>{statusNotice}</span>
          <button
            type="button"
            className="orb-btn ghost"
            onClick={() => setStatusNotice(null)}
          >
            Dismiss
          </button>
        </div>
      )}

      {!doc ? (
        <WelcomeStage
          samples={samples}
          samplesStatus={samplesStatus}
          loadingSampleId={loadingSampleId}
          creatingDoc={creatingDoc}
          onNewDocumentClick={() => void handleNewDocument()}
          onOpenFileClick={() => fileInputRef.current?.click()}
          onLoadSample={handleLoadSample}
        />
      ) : (
        <div className="orb-main">
          {showOutline && (
            <OutlineSidebar
              document={doc}
              overlayCount={doc.kind === 'pdf' ? pdfOverlays.length : 0}
              onJumpToBlock={handleJumpToBlock}
              onJumpToPage={handleJumpToPage}
            />
          )}

          <main className="orb-stage">
            {doc.kind === 'markdown' && (
              <MarkdownWorkspace
                markdown={markdownDraft}
                ir={doc.ir}
                mode={mdMode}
                zoom={zoom}
                onChangeMarkdown={handleMarkdownChange}
              />
            )}

            {doc.kind === 'word' && (
              <DocumentIrView
                key={docSessionId}
                ref={editorRef}
                ir={doc.ir}
                zoom={zoom}
                editable={wordEditMode}
                autoFocusNonce={autoFocusNonce}
                externalSyncRev={externalSyncRev}
                findQuery={findOpen ? findQuery : ''}
                findCaseSensitive={findCaseSensitive}
                activeFindMatchIndex={findActiveIndex}
                onFindMatchCountChange={setFindMatchCount}
                onLiveDirty={handleLiveDirty}
                onApplyEdit={handleApplyWordEdit}
                onApplyEditsBatch={enqueueWordOps}
                onSelectionStateChange={setEditorSelection}
                onRequestLinkDialog={() => setLinkOpen(true)}
              />
            )}

            {doc.kind === 'pdf' && rawBytes && (
              <PdfWorkspace
                rawPdf={rawBytes}
                inspection={doc.inspection}
                zoom={zoom}
                jumpToPageRequest={jumpToPageRequest}
                focusFieldRequest={focusFieldRequest}
                formValues={pdfFormValues}
                dirtyFields={pdfDirtyFields}
                highlightFields={pdfHighlightFields}
                activeFieldName={pdfActiveFieldName}
                overlays={pdfOverlays}
                activeOverlayTool={pdfActiveOverlayTool}
                selectedOverlayId={pdfSelectedOverlayId}
                overlayDefaultStyle={pdfOverlayDefaultStyle}
                onOverlayToolChange={setPdfActiveOverlayTool}
                onOverlayDefaultStyleChange={handleOverlayDefaultStyleChange}
                onSelectOverlay={setPdfSelectedOverlayId}
                onAddOverlay={handleAddPdfOverlay}
                onUpdateOverlay={handleUpdatePdfOverlay}
                onDeleteOverlay={handleDeletePdfOverlay}
                onDuplicateOverlay={handleDuplicatePdfOverlay}
                onFieldChange={handlePdfFieldChange}
                onActiveFieldChange={setPdfActiveFieldName}
                onVisiblePageChange={setCurrentPage}
                onSelectSignature={() => {
                  setInspectorTab('signatures');
                  setShowInspector(true);
                }}
              />
            )}
          </main>

          {showInspector && (
            <InspectorSidebar
              document={doc}
              activeTab={inspectorTab}
              onTabChange={setInspectorTab}
              formValues={pdfFormValues}
              dirtyFields={pdfDirtyFields}
              activeFieldName={pdfActiveFieldName}
              highlightFields={pdfHighlightFields}
              onToggleHighlightFields={() => setPdfHighlightFields((v) => !v)}
              overlays={pdfOverlays}
              overlaysDirty={pdfOverlaysDirty}
              selectedOverlayId={pdfSelectedOverlayId}
              onFocusOverlay={handleFocusPdfOverlay}
              onDeleteOverlay={handleDeletePdfOverlay}
              canUndoForms={pdfUndoDepth > 0}
              canRedoForms={pdfRedoDepth > 0}
              onUndoForms={handlePdfUndo}
              onRedoForms={handlePdfRedo}
              onRevertField={handleRevertPdfField}
              onFocusField={handleFocusPdfField}
              trustedRootsPem={trustedRootsPem}
              onAddTrustedRoot={(pem) => {
                if (!trustedRootsPem.includes(pem)) {
                  void reverifyWithRoots([...trustedRootsPem, pem]);
                }
              }}
              onClearTrustedRoots={() => void reverifyWithRoots([])}
              onJumpToPage={handleJumpToPage}
              onResetFormEdits={handleResetPdfForms}
              onExportPdf={handleExportPdf}
              exportBusy={exportBusy}
            />
          )}
        </div>
      )}

      <footer className="orb-statusbar">
        <div className="orb-statusbar-group">
          <span>Rust/WASM Core · Client-Side Only</span>
          {doc?.kind === 'pdf' && (
            <span>
              PDF {doc.inspection.pdfVersion} · {doc.inspection.pageCount} page(s) ·{' '}
              {doc.inspection.signatures.length} signature(s)
              {pdfOverlays.length > 0 ? ` · ${pdfOverlays.length} overlay(s)` : ''}
            </span>
          )}
          {(doc?.kind === 'markdown' || doc?.kind === 'word') && (
            <span>
              {doc.ir.metadata.wordCount.toLocaleString()} words ·{' '}
              {doc.ir.blocks.length} blocks
            </span>
          )}
        </div>
        <div className="orb-statusbar-group">
          <span>
            Theme: {mode} ({resolvedTheme.name}) · 6-color palette
          </span>
        </div>
      </footer>
    </div>
  );
};

export const App: React.FC = () => (
  <ThemeProvider>
    <OrbAppInner />
  </ThemeProvider>
);
