import React, { useEffect, useMemo, useRef } from 'react';
import {
  pdfRectToViewport,
  viewportRectToPdf,
  type ViewportRect,
} from '../adapters/pdf/types';
import type {
  PdfOverlay,
  PdfOverlayFont,
  PdfOverlayTool,
  PdfPageMetrics,
} from '../types';
import {
  createOverlayAtViewportPoint,
  overlayZRank,
  type OverlayDefaultStyle,
} from '../utils/pdfOverlays';

interface PdfOverlayLayerProps {
  metrics: PdfPageMetrics;
  scale: number;
  overlays: PdfOverlay[];
  activeTool: PdfOverlayTool;
  selectedOverlayId: string | null;
  defaultStyle: OverlayDefaultStyle;
  onSelectOverlay: (id: string | null) => void;
  onAddOverlay: (overlay: PdfOverlay) => void;
  onUpdateOverlay: (
    id: string,
    patch: Partial<PdfOverlay>,
    options?: { recordHistory?: boolean; coalesceKey?: string },
  ) => void;
}

interface DragState {
  mode: 'move' | 'resize';
  overlayId: string;
  startClientX: number;
  startClientY: number;
  origVp: ViewportRect;
  recordedHistory: boolean;
}

function cssFontFamily(font: PdfOverlayFont): string {
  switch (font) {
    case 'times':
      return 'var(--orb-font-doc)';
    case 'courier':
      return 'var(--orb-font-mono)';
    default:
      return 'var(--orb-font-ui)';
  }
}

export const PdfOverlayLayer: React.FC<PdfOverlayLayerProps> = ({
  metrics,
  scale,
  overlays,
  activeTool,
  selectedOverlayId,
  defaultStyle,
  onSelectOverlay,
  onAddOverlay,
  onUpdateOverlay,
}) => {
  const layerRef = useRef<HTMLDivElement | null>(null);
  const dragRef = useRef<DragState | null>(null);
  const pendingFocusIdRef = useRef<string | null>(null);

  const pageWidth = Math.round(metrics.width * scale);
  const pageHeight = Math.round(metrics.height * scale);

  const orderedOverlays = useMemo(
    () =>
      [...overlays].sort((a, b) => overlayZRank(a.kind) - overlayZRank(b.kind)),
    [overlays],
  );

  useEffect(() => {
    const focusId = pendingFocusIdRef.current;
    if (!focusId) return;
    const el = document.getElementById(`pdf-overlay-input-${focusId}`) as
      | HTMLTextAreaElement
      | null;
    if (el) {
      pendingFocusIdRef.current = null;
      el.focus({ preventScroll: true });
      const len = el.value.length;
      el.setSelectionRange(len, len);
    }
  }, [overlays]);

  const handleLayerPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    if (e.target !== e.currentTarget) return;

    if (activeTool === 'select') {
      if (selectedOverlayId !== null) {
        onSelectOverlay(null);
      }
      return;
    }

    e.preventDefault();
    const bounds = layerRef.current?.getBoundingClientRect();
    if (!bounds) return;

    const clickX = e.clientX - bounds.left;
    const clickY = e.clientY - bounds.top;
    const created = createOverlayAtViewportPoint(
      activeTool,
      clickX,
      clickY,
      metrics,
      scale,
      defaultStyle,
    );
    if (created.kind === 'text') {
      pendingFocusIdRef.current = created.id;
    }
    onAddOverlay(created);
    onSelectOverlay(created.id);
  };

  const startDrag = (
    e: React.PointerEvent<HTMLElement>,
    overlay: PdfOverlay,
    mode: 'move' | 'resize',
  ) => {
    if (e.button !== 0) return;
    e.stopPropagation();
    e.preventDefault();
    onSelectOverlay(overlay.id);
    const origVp = pdfRectToViewport(overlay.rect, metrics, scale);
    dragRef.current = {
      mode,
      overlayId: overlay.id,
      startClientX: e.clientX,
      startClientY: e.clientY,
      origVp,
      recordedHistory: false,
    };
    e.currentTarget.setPointerCapture(e.pointerId);
  };

  const handlePointerMove = (e: React.PointerEvent<HTMLElement>) => {
    const drag = dragRef.current;
    if (!drag) return;
    const dx = e.clientX - drag.startClientX;
    const dy = e.clientY - drag.startClientY;
    if (!drag.recordedHistory && Math.hypot(dx, dy) < 2) {
      return;
    }

    let nextVp: ViewportRect;
    if (drag.mode === 'move') {
      const left = Math.max(
        0,
        Math.min(Math.max(0, pageWidth - drag.origVp.width), drag.origVp.left + dx),
      );
      const top = Math.max(
        0,
        Math.min(Math.max(0, pageHeight - drag.origVp.height), drag.origVp.top + dy),
      );
      nextVp = { left, top, width: drag.origVp.width, height: drag.origVp.height };
    } else {
      const minSide = Math.max(12, Math.round(12 * scale));
      const width = Math.max(
        minSide,
        Math.min(pageWidth - drag.origVp.left, drag.origVp.width + dx),
      );
      const height = Math.max(
        minSide,
        Math.min(pageHeight - drag.origVp.top, drag.origVp.height + dy),
      );
      nextVp = { left: drag.origVp.left, top: drag.origVp.top, width, height };
    }

    const recordHistory = !drag.recordedHistory;
    drag.recordedHistory = true;
    const nextPdfRect = viewportRectToPdf(nextVp, metrics, scale);
    onUpdateOverlay(drag.overlayId, { rect: nextPdfRect }, { recordHistory });
  };

  const finishDrag = (e: React.PointerEvent<HTMLElement>) => {
    if (dragRef.current) {
      dragRef.current = null;
      if (e.currentTarget.hasPointerCapture(e.pointerId)) {
        e.currentTarget.releasePointerCapture(e.pointerId);
      }
    }
  };

  const placingClass =
    activeTool === 'select'
      ? ''
      : activeTool === 'text' || activeTool === 'date'
        ? 'is-placing is-text-cursor'
        : 'is-placing';

  return (
    <div
      ref={layerRef}
      className={`orb-pdf-overlay-layer ${placingClass}`}
      onPointerDown={handleLayerPointerDown}
    >
      {orderedOverlays.map((ov) => {
        const box = pdfRectToViewport(ov.rect, metrics, scale);
        const isSelected = selectedOverlayId === ov.id;
        const domId = `pdf-overlay-${ov.id}`;
        const inkClass = ov.kind === 'whiteout' ? '' : `ink-${ov.color}`;

        if (ov.kind === 'text') {
          const pxFont = Math.max(7, ov.fontSize * scale);
          return (
            <div
              key={ov.id}
              id={domId}
              className={`orb-pdf-overlay-item is-text ${inkClass} ${isSelected ? 'is-selected' : ''}`}
              style={{
                left: `${box.left}px`,
                top: `${box.top}px`,
                width: `${box.width}px`,
                height: `${box.height}px`,
              }}
              onPointerDown={(e) => {
                e.stopPropagation();
                onSelectOverlay(ov.id);
              }}
            >
              <div
                className="orb-overlay-drag-grip"
                title="Drag to move"
                onPointerDown={(e) => startDrag(e, ov, 'move')}
                onPointerMove={handlePointerMove}
                onPointerUp={finishDrag}
                onPointerCancel={finishDrag}
              />
              <textarea
                id={`pdf-overlay-input-${ov.id}`}
                className="orb-overlay-textarea"
                placeholder="Type here…"
                value={ov.text}
                aria-label="Freeform text overlay"
                style={{
                  fontSize: `${pxFont}px`,
                  fontFamily: cssFontFamily(ov.font),
                  fontWeight: ov.bold ? 700 : 400,
                }}
                onFocus={() => onSelectOverlay(ov.id)}
                onChange={(e) => {
                  const nextText = e.target.value;
                  const patch: Partial<PdfOverlay> = { text: nextText };
                  // Gently grow box height if multiline content overflows current box
                  const target = e.currentTarget;
                  if (target.scrollHeight > target.clientHeight + 2) {
                    const grownH = Math.min(pageHeight - box.top, target.scrollHeight + 4);
                    patch.rect = viewportRectToPdf(
                      { left: box.left, top: box.top, width: box.width, height: grownH },
                      metrics,
                      scale,
                    );
                  }
                  onUpdateOverlay(ov.id, patch, {
                    recordHistory: true,
                    coalesceKey: `overlay-text:${ov.id}`,
                  });
                }}
              />
              {isSelected && (
                <div
                  className="orb-overlay-resize-handle"
                  title="Drag to resize"
                  onPointerDown={(e) => startDrag(e, ov, 'resize')}
                  onPointerMove={handlePointerMove}
                  onPointerUp={finishDrag}
                  onPointerCancel={finishDrag}
                />
              )}
            </div>
          );
        }

        if (ov.kind === 'whiteout') {
          return (
            <div
              key={ov.id}
              id={domId}
              className={`orb-pdf-overlay-item orb-pdf-overlay-whiteout ${isSelected ? 'is-selected' : ''}`}
              style={{
                left: `${box.left}px`,
                top: `${box.top}px`,
                width: `${box.width}px`,
                height: `${box.height}px`,
              }}
              title="Whiteout mask — drag to move"
              onPointerDown={(e) => startDrag(e, ov, 'move')}
              onPointerMove={handlePointerMove}
              onPointerUp={finishDrag}
              onPointerCancel={finishDrag}
            >
              {isSelected && (
                <div
                  className="orb-overlay-resize-handle"
                  title="Drag to resize"
                  onPointerDown={(e) => startDrag(e, ov, 'resize')}
                  onPointerMove={handlePointerMove}
                  onPointerUp={finishDrag}
                  onPointerCancel={finishDrag}
                />
              )}
            </div>
          );
        }

        // Vector marks: Checkmark, Cross, Dot
        return (
          <div
            key={ov.id}
            id={domId}
            className={`orb-pdf-overlay-item is-mark ${inkClass} ${isSelected ? 'is-selected' : ''}`}
            style={{
              left: `${box.left}px`,
              top: `${box.top}px`,
              width: `${box.width}px`,
              height: `${box.height}px`,
            }}
            title={`${ov.kind} mark — drag to move`}
            onPointerDown={(e) => startDrag(e, ov, 'move')}
            onPointerMove={handlePointerMove}
            onPointerUp={finishDrag}
            onPointerCancel={finishDrag}
          >
            <svg viewBox="0 0 100 100" className="orb-overlay-mark-svg" aria-hidden="true">
              {ov.kind === 'checkmark' && (
                <polyline
                  points="15,52 39,80 85,20"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="14"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                />
              )}
              {ov.kind === 'cross' && (
                <>
                  <line
                    x1="20"
                    y1="20"
                    x2="80"
                    y2="80"
                    stroke="currentColor"
                    strokeWidth="14"
                    strokeLinecap="round"
                  />
                  <line
                    x1="20"
                    y1="80"
                    x2="80"
                    y2="20"
                    stroke="currentColor"
                    strokeWidth="14"
                    strokeLinecap="round"
                  />
                </>
              )}
              {ov.kind === 'dot' && <circle cx="50" cy="50" r="36" fill="currentColor" />}
            </svg>
            {isSelected && (
              <div
                className="orb-overlay-resize-handle"
                title="Drag to resize"
                onPointerDown={(e) => startDrag(e, ov, 'resize')}
                onPointerMove={handlePointerMove}
                onPointerUp={finishDrag}
                onPointerCancel={finishDrag}
              />
            )}
          </div>
        );
      })}
    </div>
  );
};
