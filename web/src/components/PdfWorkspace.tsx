import React, { useEffect, useMemo, useRef, useState } from 'react';
import { PdfJsPageRenderer } from '../adapters/pdf/pdfjsAdapter';
import {
  pdfRectToViewport,
  type PdfPageRenderer,
  type PdfTextSpan,
} from '../adapters/pdf/types';
import type {
  FormFieldValue,
  PdfFormField,
  PdfInspection,
  PdfOverlay,
  PdfOverlayTool,
  PdfPageMetrics,
  PdfSignatureReport,
} from '../types';
import {
  computeCombGeometry,
  isDynamicXfaInspection,
  resolveChoiceOptions,
} from '../utils/pdfForms';
import type { OverlayDefaultStyle } from '../utils/pdfOverlays';
import { PdfOverlayBar } from './PdfOverlayBar';
import { PdfOverlayLayer } from './PdfOverlayLayer';
import { XfaFormWorkspace } from './XfaFormWorkspace';

export interface FocusFieldRequest {
  fieldId: string;
  pageIndex: number;
  nonce: number;
  kind?: 'field' | 'overlay';
}

interface PdfWorkspaceProps {
  rawPdf: Uint8Array;
  inspection: PdfInspection;
  zoom: number;
  jumpToPageRequest: { page: number; nonce: number } | null;
  focusFieldRequest: FocusFieldRequest | null;
  formValues: Record<string, FormFieldValue>;
  dirtyFields: Set<string>;
  highlightFields: boolean;
  activeFieldName: string | null;
  overlays: PdfOverlay[];
  activeOverlayTool: PdfOverlayTool;
  selectedOverlayId: string | null;
  overlayDefaultStyle: OverlayDefaultStyle;
  onOverlayToolChange: (tool: PdfOverlayTool) => void;
  onOverlayDefaultStyleChange: (patch: Partial<OverlayDefaultStyle>) => void;
  onSelectOverlay: (id: string | null) => void;
  onAddOverlay: (overlay: PdfOverlay) => void;
  onUpdateOverlay: (
    id: string,
    patch: Partial<PdfOverlay>,
    options?: { recordHistory?: boolean; coalesceKey?: string },
  ) => void;
  onDeleteOverlay: (id: string) => void;
  onDuplicateOverlay: (id: string) => void;
  onFieldChange: (fieldName: string, value: FormFieldValue) => void;
  onActiveFieldChange: (fieldName: string | null) => void;
  onVisiblePageChange: (pageIndex: number) => void;
  onSelectSignature: (sig: PdfSignatureReport | null) => void;
}

interface PdfPageCanvasProps {
  renderer: PdfPageRenderer;
  rendererVersion: number;
  metrics: PdfPageMetrics;
  scale: number;
  fields: PdfFormField[];
  overlays: PdfOverlay[];
  activeOverlayTool: PdfOverlayTool;
  selectedOverlayId: string | null;
  overlayDefaultStyle: OverlayDefaultStyle;
  onSelectOverlay: (id: string | null) => void;
  onAddOverlay: (overlay: PdfOverlay) => void;
  onUpdateOverlay: (
    id: string,
    patch: Partial<PdfOverlay>,
    options?: { recordHistory?: boolean; coalesceKey?: string },
  ) => void;
  signatures: PdfSignatureReport[];
  formValues: Record<string, FormFieldValue>;
  dirtyFields: Set<string>;
  highlightFields: boolean;
  activeFieldName: string | null;
  onFieldChange: (fieldName: string, value: FormFieldValue) => void;
  onActiveFieldChange: (fieldName: string | null) => void;
  onSelectSignature: (sig: PdfSignatureReport | null) => void;
  registerPageEl: (pageIndex: number, el: HTMLDivElement | null) => void;
}

const PdfPageView: React.FC<PdfPageCanvasProps> = ({
  renderer,
  rendererVersion,
  metrics,
  scale,
  fields,
  overlays,
  activeOverlayTool,
  selectedOverlayId,
  overlayDefaultStyle,
  onSelectOverlay,
  onAddOverlay,
  onUpdateOverlay,
  signatures,
  formValues,
  dirtyFields,
  highlightFields,
  activeFieldName,
  onFieldChange,
  onActiveFieldChange,
  onSelectSignature,
  registerPageEl,
}) => {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const [textSpans, setTextSpans] = useState<PdfTextSpan[]>([]);

  const width = Math.round(metrics.width * scale);
  const height = Math.round(metrics.height * scale);

  useEffect(() => {
    let cancelled = false;
    const canvas = canvasRef.current;
    if (!canvas) return;

    renderer
      .renderPage(metrics.pageIndex, canvas, scale)
      .then(() => renderer.getTextSpans(metrics.pageIndex, scale))
      .then((spans) => {
        if (!cancelled) setTextSpans(spans);
      })
      .catch(() => {
        // Ignore cancelled render race on rapid zoom
      });

    return () => {
      cancelled = true;
    };
  }, [renderer, rendererVersion, metrics.pageIndex, scale]);

  const sigByField = useMemo(() => {
    const map = new Map<string, PdfSignatureReport>();
    for (const s of signatures) {
      map.set(s.fieldName, s);
    }
    return map;
  }, [signatures]);

  const visibleFields = useMemo(() => fields.filter((f) => !f.hidden), [fields]);

  return (
    <div
      ref={(el) => registerPageEl(metrics.pageIndex, el)}
      data-page-index={metrics.pageIndex}
      className="orb-pdf-page-shell"
      style={{ width: `${width}px`, height: `${height}px` }}
    >
      <canvas ref={canvasRef} />

      <div className="orb-pdf-text-layer" aria-hidden="true">
        {textSpans.map((span, idx) => (
          <span
            key={idx}
            className="orb-pdf-text-span"
            style={{
              left: `${span.left}px`,
              top: `${span.top}px`,
              fontSize: `${Math.max(6, span.fontSize)}px`,
            }}
          >
            {span.text}
          </span>
        ))}
      </div>

      <div
        className={`orb-pdf-form-layer ${highlightFields ? '' : 'is-subtle'}`}
      >
        {visibleFields.map((field) => {
          const box = pdfRectToViewport(field.rect, metrics, scale);
          const curVal = formValues[field.name] ?? field.value;
          const dirty = dirtyFields.has(field.name);
          const isActive = activeFieldName === field.name;
          const baseFontSize = field.fontSize
            ? Math.max(7, Math.min(box.height * 0.85, field.fontSize * scale))
            : Math.max(8, Math.min(14, Math.round(box.height * 0.58)));
          const titleText = field.tooltip?.trim() || field.optionLabel || field.name;
          const stateClasses = `${dirty ? 'is-dirty' : ''} ${isActive ? 'is-active' : ''} ${field.readOnly ? 'is-readonly' : ''}`;
          const domId = `pdf-field-${field.id}`;

          if (field.fieldType === 'signature') {
            const sig = sigByField.get(field.name) ?? signatures[0] ?? null;
            const invalid = sig ? sig.integrity !== 'valid' : false;
            return (
              <button
                key={field.id}
                type="button"
                className={`orb-pdf-sig-hotspot ${invalid ? 'invalid' : ''}`}
                style={{
                  left: `${box.left}px`,
                  top: `${box.top}px`,
                  width: `${box.width}px`,
                  height: `${box.height}px`,
                }}
                title={`Inspect digital signature: ${titleText}`}
                aria-label={`Inspect digital signature ${titleText}`}
                onClick={() => onSelectSignature(sig)}
              />
            );
          }

          if (field.fieldType === 'checkbox') {
            const targetState = field.onState ?? 'Yes';
            const checked = field.mutuallyExclusive
              ? curVal.kind === 'choice' && curVal.value === targetState
              : curVal.kind === 'bool'
                ? curVal.value
                : false;

            return (
              <input
                key={field.id}
                id={domId}
                data-field-name={field.name}
                type="checkbox"
                className={`orb-pdf-field-checkbox ${stateClasses}`}
                checked={checked}
                disabled={field.readOnly}
                required={field.required}
                aria-label={titleText}
                title={titleText}
                style={{
                  left: `${box.left}px`,
                  top: `${box.top}px`,
                  width: `${box.width}px`,
                  height: `${box.height}px`,
                }}
                onFocus={() => onActiveFieldChange(field.name)}
                onBlur={() => onActiveFieldChange(null)}
                onChange={(e) => {
                  if (field.mutuallyExclusive) {
                    onFieldChange(field.name, {
                      kind: 'choice',
                      value: e.target.checked ? targetState : 'Off',
                    });
                  } else {
                    onFieldChange(field.name, { kind: 'bool', value: e.target.checked });
                  }
                }}
              />
            );
          }

          if (field.fieldType === 'radio') {
            const targetState = field.onState ?? 'Yes';
            const selected = curVal.kind === 'choice' && curVal.value === targetState;
            const radioLabel = field.optionLabel
              ? `${field.tooltip?.trim() || field.name}: ${field.optionLabel}`
              : `${field.tooltip?.trim() || field.name}: ${targetState}`;

            return (
              <input
                key={field.id}
                id={domId}
                data-field-name={field.name}
                type="radio"
                name={`pdf-radio-${field.name}`}
                className={`orb-pdf-field-radio ${stateClasses}`}
                checked={selected}
                disabled={field.readOnly}
                required={field.required}
                aria-label={radioLabel}
                title={radioLabel}
                style={{
                  left: `${box.left}px`,
                  top: `${box.top}px`,
                  width: `${box.width}px`,
                  height: `${box.height}px`,
                }}
                onFocus={() => onActiveFieldChange(field.name)}
                onBlur={() => onActiveFieldChange(null)}
                onClick={() => {
                  if (selected && !field.noToggleToOff && !field.readOnly) {
                    onFieldChange(field.name, { kind: 'choice', value: 'Off' });
                  }
                }}
                onChange={() =>
                  onFieldChange(field.name, { kind: 'choice', value: targetState })
                }
              />
            );
          }

          if (field.fieldType === 'dropdown') {
            const selectedVal = curVal.kind === 'choice' ? curVal.value : '';
            const opts = resolveChoiceOptions(field, selectedVal);
            const matchedOpt = opts.find(
              (o) => o.exportValue === selectedVal || o.label === selectedVal,
            );
            const normalizedVal = matchedOpt ? matchedOpt.exportValue : selectedVal;

            if (field.editable) {
              const listId = `pdf-datalist-${field.id}`;
              return (
                <React.Fragment key={field.id}>
                  <input
                    id={domId}
                    data-field-name={field.name}
                    type="text"
                    list={listId}
                    className={`orb-pdf-field ${stateClasses}`}
                    value={selectedVal}
                    readOnly={field.readOnly}
                    required={field.required}
                    aria-label={titleText}
                    title={titleText}
                    style={{
                      left: `${box.left}px`,
                      top: `${box.top}px`,
                      width: `${box.width}px`,
                      height: `${box.height}px`,
                      fontSize: `${baseFontSize}px`,
                      textAlign: field.alignment,
                      padding: box.height < 18 ? '0 3px' : '1px 4px',
                    }}
                    onFocus={() => onActiveFieldChange(field.name)}
                    onBlur={() => onActiveFieldChange(null)}
                    onChange={(e) =>
                      onFieldChange(field.name, { kind: 'choice', value: e.target.value })
                    }
                  />
                  <datalist id={listId}>
                    {opts.map((opt, idx) => (
                      <option key={`${opt.exportValue}-${idx}`} value={opt.exportValue}>
                        {opt.label}
                      </option>
                    ))}
                  </datalist>
                </React.Fragment>
              );
            }

            const hasEmptyOpt = opts.some((o) => o.exportValue === '');
            return (
              <select
                key={field.id}
                id={domId}
                data-field-name={field.name}
                className={`orb-pdf-field ${stateClasses}`}
                value={normalizedVal}
                disabled={field.readOnly}
                required={field.required}
                aria-label={titleText}
                title={titleText}
                style={{
                  left: `${box.left}px`,
                  top: `${box.top}px`,
                  width: `${box.width}px`,
                  height: `${box.height}px`,
                  fontSize: `${baseFontSize}px`,
                  padding: box.height < 18 ? '0 2px' : '1px 4px',
                }}
                onFocus={() => onActiveFieldChange(field.name)}
                onBlur={() => onActiveFieldChange(null)}
                onChange={(e) =>
                  onFieldChange(field.name, { kind: 'choice', value: e.target.value })
                }
              >
                {!hasEmptyOpt && <option value="" />}
                {opts.map((opt, idx) => (
                  <option key={`${opt.exportValue}-${idx}`} value={opt.exportValue}>
                    {opt.label}
                  </option>
                ))}
              </select>
            );
          }

          if (field.fieldType === 'listbox') {
            const multiSelected =
              curVal.kind === 'multiChoice'
                ? curVal.value
                : curVal.kind === 'choice' && curVal.value
                  ? [curVal.value]
                  : [];
            const opts = resolveChoiceOptions(
              field,
              field.multiSelect ? multiSelected : multiSelected[0] ?? '',
            );
            const listFontSize = field.fontSize
              ? Math.max(8, field.fontSize * scale)
              : Math.max(9, Math.round(10 * scale));
            const visibleRows = Math.max(
              2,
              Math.min(Math.max(2, opts.length), Math.round(box.height / (listFontSize * 1.45))),
            );

            if (field.multiSelect) {
              const normalizedSelected = multiSelected.map((val) => {
                const found = opts.find((o) => o.exportValue === val || o.label === val);
                return found ? found.exportValue : val;
              });
              return (
                <select
                  key={field.id}
                  id={domId}
                  data-field-name={field.name}
                  multiple
                  size={visibleRows}
                  className={`orb-pdf-field orb-pdf-field-listbox ${stateClasses}`}
                  value={normalizedSelected}
                  disabled={field.readOnly}
                  required={field.required}
                  aria-label={titleText}
                  title={titleText}
                  style={{
                    left: `${box.left}px`,
                    top: `${box.top}px`,
                    width: `${box.width}px`,
                    height: `${box.height}px`,
                    fontSize: `${listFontSize}px`,
                  }}
                  onFocus={() => onActiveFieldChange(field.name)}
                  onBlur={() => onActiveFieldChange(null)}
                  onChange={(e) => {
                    const values = Array.from(e.target.selectedOptions, (o) => o.value);
                    onFieldChange(field.name, { kind: 'multiChoice', value: values });
                  }}
                >
                  {opts.map((opt, idx) => (
                    <option key={`${opt.exportValue}-${idx}`} value={opt.exportValue}>
                      {opt.label}
                    </option>
                  ))}
                </select>
              );
            }

            const singleVal = multiSelected[0] ?? '';
            const matchedSingle = opts.find(
              (o) => o.exportValue === singleVal || o.label === singleVal,
            );
            const normalizedSingle = matchedSingle ? matchedSingle.exportValue : singleVal;

            return (
              <select
                key={field.id}
                id={domId}
                data-field-name={field.name}
                size={visibleRows}
                className={`orb-pdf-field orb-pdf-field-listbox ${stateClasses}`}
                value={normalizedSingle}
                disabled={field.readOnly}
                required={field.required}
                aria-label={titleText}
                title={titleText}
                style={{
                  left: `${box.left}px`,
                  top: `${box.top}px`,
                  width: `${box.width}px`,
                  height: `${box.height}px`,
                  fontSize: `${listFontSize}px`,
                }}
                onFocus={() => onActiveFieldChange(field.name)}
                onBlur={() => onActiveFieldChange(null)}
                onChange={(e) =>
                  onFieldChange(field.name, { kind: 'choice', value: e.target.value })
                }
              >
                {opts.map((opt, idx) => (
                  <option key={`${opt.exportValue}-${idx}`} value={opt.exportValue}>
                    {opt.label}
                  </option>
                ))}
              </select>
            );
          }

          if (field.fieldType === 'text') {
            const textVal = curVal.kind === 'text' ? curVal.value : '';
            if (field.multiline) {
              const areaFontSize = field.fontSize
                ? Math.max(7, field.fontSize * scale)
                : Math.max(9, Math.round(10.5 * scale));
              return (
                <textarea
                  key={field.id}
                  id={domId}
                  data-field-name={field.name}
                  className={`orb-pdf-field orb-pdf-field-textarea ${stateClasses}`}
                  value={textVal}
                  readOnly={field.readOnly}
                  required={field.required}
                  maxLength={field.maxLen ?? undefined}
                  aria-label={titleText}
                  title={titleText}
                  style={{
                    left: `${box.left}px`,
                    top: `${box.top}px`,
                    width: `${box.width}px`,
                    height: `${box.height}px`,
                    fontSize: `${areaFontSize}px`,
                    textAlign: field.alignment,
                  }}
                  onFocus={() => onActiveFieldChange(field.name)}
                  onBlur={() => onActiveFieldChange(null)}
                  onChange={(e) =>
                    onFieldChange(field.name, { kind: 'text', value: e.target.value })
                  }
                />
              );
            }

            if (field.comb && field.maxLen && field.maxLen > 0) {
              const comb = computeCombGeometry(
                box.width,
                box.height,
                field.maxLen,
                field.fontSize,
                scale,
              );
              return (
                <input
                  key={field.id}
                  id={domId}
                  data-field-name={field.name}
                  type="text"
                  className={`orb-pdf-field orb-pdf-field-comb ${stateClasses}`}
                  value={textVal}
                  readOnly={field.readOnly}
                  required={field.required}
                  maxLength={field.maxLen}
                  aria-label={titleText}
                  title={titleText}
                  style={{
                    left: `${box.left}px`,
                    top: `${box.top}px`,
                    width: `${box.width}px`,
                    height: `${box.height}px`,
                    fontSize: `${comb.fontSize}px`,
                    letterSpacing: `${comb.letterSpacing}px`,
                    paddingLeft: `${comb.paddingLeft}px`,
                    paddingRight: '0px',
                  }}
                  onFocus={() => onActiveFieldChange(field.name)}
                  onBlur={() => onActiveFieldChange(null)}
                  onChange={(e) =>
                    onFieldChange(field.name, { kind: 'text', value: e.target.value })
                  }
                />
              );
            }

            return (
              <input
                key={field.id}
                id={domId}
                data-field-name={field.name}
                type={field.password ? 'password' : 'text'}
                className={`orb-pdf-field ${stateClasses}`}
                value={textVal}
                readOnly={field.readOnly}
                required={field.required}
                maxLength={field.maxLen ?? undefined}
                aria-label={titleText}
                title={titleText}
                style={{
                  left: `${box.left}px`,
                  top: `${box.top}px`,
                  width: `${box.width}px`,
                  height: `${box.height}px`,
                  fontSize: `${baseFontSize}px`,
                  textAlign: field.alignment,
                  padding: box.height < 18 ? '0 3px' : '1px 4px',
                }}
                onFocus={() => onActiveFieldChange(field.name)}
                onBlur={() => onActiveFieldChange(null)}
                onChange={(e) =>
                  onFieldChange(field.name, { kind: 'text', value: e.target.value })
                }
              />
            );
          }

          return null;
        })}
      </div>

      <PdfOverlayLayer
        metrics={metrics}
        scale={scale}
        overlays={overlays}
        activeTool={activeOverlayTool}
        selectedOverlayId={selectedOverlayId}
        defaultStyle={overlayDefaultStyle}
        onSelectOverlay={onSelectOverlay}
        onAddOverlay={onAddOverlay}
        onUpdateOverlay={onUpdateOverlay}
      />

      <span className="orb-pdf-page-num">Page {metrics.pageIndex + 1}</span>
    </div>
  );
};

export const PdfWorkspace: React.FC<PdfWorkspaceProps> = ({
  rawPdf,
  inspection,
  zoom,
  jumpToPageRequest,
  focusFieldRequest,
  formValues,
  dirtyFields,
  highlightFields,
  activeFieldName,
  overlays,
  activeOverlayTool,
  selectedOverlayId,
  overlayDefaultStyle,
  onOverlayToolChange,
  onOverlayDefaultStyleChange,
  onSelectOverlay,
  onAddOverlay,
  onUpdateOverlay,
  onDeleteOverlay,
  onDuplicateOverlay,
  onFieldChange,
  onActiveFieldChange,
  onVisiblePageChange,
  onSelectSignature,
}) => {
  const rendererRef = useRef<PdfPageRenderer | null>(null);
  const [rendererVersion, setRendererVersion] = useState(0);
  const [renderError, setRenderError] = useState<string | null>(null);
  const [xfaViewMode, setXfaViewMode] = useState<'form' | 'raw'>('form');
  const pageElsRef = useRef<Map<number, HTMLDivElement>>(new Map());
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const lastFocusNonceRef = useRef<number | null>(null);

  const isDynamicXfa = isDynamicXfaInspection(inspection);

  if (!rendererRef.current) {
    rendererRef.current = new PdfJsPageRenderer();
  }

  useEffect(() => {
    setXfaViewMode('form');
  }, [rawPdf]);

  useEffect(() => {
    if (isDynamicXfa && xfaViewMode === 'form') return;
    let cancelled = false;
    const renderer = rendererRef.current!;
    setRenderError(null);
    renderer
      .load(rawPdf)
      .then(() => {
        if (!cancelled) {
          setRendererVersion((v) => v + 1);
        }
      })
      .catch((err) => {
        if (!cancelled) {
          setRenderError(err instanceof Error ? err.message : String(err));
        }
      });

    return () => {
      cancelled = true;
    };
  }, [rawPdf, isDynamicXfa, xfaViewMode]);

  useEffect(() => {
    const renderer = rendererRef.current;
    return () => {
      renderer?.destroy().catch(() => {});
    };
  }, []);

  useEffect(() => {
    if (!jumpToPageRequest) return;
    const el = pageElsRef.current.get(jumpToPageRequest.page);
    if (el) {
      el.scrollIntoView({ behavior: 'smooth', block: 'start' });
    }
  }, [jumpToPageRequest]);

  useEffect(() => {
    if (!focusFieldRequest || lastFocusNonceRef.current === focusFieldRequest.nonce) return;
    lastFocusNonceRef.current = focusFieldRequest.nonce;
    const isOverlayReq = focusFieldRequest.kind === 'overlay';
    if (isDynamicXfa) {
      setXfaViewMode(isOverlayReq ? 'raw' : 'form');
    }
    const focusNow = () => {
      if (isOverlayReq) {
        const inputEl = document.getElementById(
          `pdf-overlay-input-${focusFieldRequest.fieldId}`,
        ) as HTMLElement | null;
        const boxEl = document.getElementById(
          `pdf-overlay-${focusFieldRequest.fieldId}`,
        ) as HTMLElement | null;
        const target = inputEl ?? boxEl;
        if (target) {
          target.scrollIntoView({ behavior: 'smooth', block: 'center', inline: 'nearest' });
          if (inputEl) inputEl.focus({ preventScroll: true });
          return true;
        }
        return false;
      }
      const targetInput = document.getElementById(
        `pdf-field-${focusFieldRequest.fieldId}`,
      ) as HTMLElement | null;
      if (targetInput) {
        targetInput.scrollIntoView({ behavior: 'smooth', block: 'center', inline: 'nearest' });
        targetInput.focus({ preventScroll: true });
        return true;
      }
      return false;
    };
    if (focusNow()) return;
    const raf = window.requestAnimationFrame(() => {
      if (!focusNow()) {
        const pageEl = pageElsRef.current.get(focusFieldRequest.pageIndex);
        if (pageEl) {
          pageEl.scrollIntoView({ behavior: 'smooth', block: 'start' });
        }
      }
    });
    return () => window.cancelAnimationFrame(raf);
  }, [focusFieldRequest, isDynamicXfa]);

  useEffect(() => {
    if (isDynamicXfa && xfaViewMode === 'form') return;
    const container = scrollRef.current;
    if (!container) return;
    const observer = new IntersectionObserver(
      (entries) => {
        let bestPage: number | null = null;
        let bestRatio = 0;
        for (const entry of entries) {
          if (entry.isIntersecting && entry.intersectionRatio > bestRatio) {
            const idx = Number((entry.target as HTMLElement).dataset.pageIndex);
            if (!Number.isNaN(idx)) {
              bestPage = idx;
              bestRatio = entry.intersectionRatio;
            }
          }
        }
        if (bestPage !== null) {
          onVisiblePageChange(bestPage);
        }
      },
      { root: container, threshold: [0.25, 0.55, 0.85] },
    );

    for (const el of pageElsRef.current.values()) {
      observer.observe(el);
    }
    return () => observer.disconnect();
  }, [inspection.pages.length, onVisiblePageChange, rendererVersion, isDynamicXfa, xfaViewMode]);

  const fieldsByPage = useMemo(() => {
    const map = new Map<number, PdfFormField[]>();
    for (const f of inspection.formFields) {
      const list = map.get(f.pageIndex) ?? [];
      list.push(f);
      map.set(f.pageIndex, list);
    }
    return map;
  }, [inspection.formFields]);

  const overlaysByPage = useMemo(() => {
    const map = new Map<number, PdfOverlay[]>();
    for (const ov of overlays) {
      const list = map.get(ov.pageIndex) ?? [];
      list.push(ov);
      map.set(ov.pageIndex, list);
    }
    return map;
  }, [overlays]);

  const selectedOverlay = useMemo(
    () => (selectedOverlayId ? (overlays.find((o) => o.id === selectedOverlayId) ?? null) : null),
    [overlays, selectedOverlayId],
  );

  const registerPageEl = (pageIndex: number, el: HTMLDivElement | null) => {
    if (el) {
      pageElsRef.current.set(pageIndex, el);
    } else {
      pageElsRef.current.delete(pageIndex);
    }
  };

  const scale = zoom * 1.15;
  const showingPdfPages = !isDynamicXfa || xfaViewMode === 'raw';

  return (
    <>
      {isDynamicXfa && inspection.xfaForm && (
        <div className="orb-xfa-modebar" role="region" aria-label="Dynamic XFA view mode">
          <div className="orb-xfa-modebar-info">
            <span className="orb-badge positive">Dynamic XFA</span>
            <span>
              Interactive form parsed from embedded XFA template &amp; datasets
            </span>
          </div>
          <div className="orb-xfa-modebar-tabs" role="tablist" aria-label="XFA view switcher">
            <button
              id="orb-xfa-view-form"
              type="button"
              role="tab"
              aria-selected={xfaViewMode === 'form'}
              className={`orb-xfa-mode-btn ${xfaViewMode === 'form' ? 'is-active' : ''}`}
              onClick={() => setXfaViewMode('form')}
            >
              Interactive Form
            </button>
            <button
              id="orb-xfa-view-raw"
              type="button"
              role="tab"
              aria-selected={xfaViewMode === 'raw'}
              className={`orb-xfa-mode-btn ${xfaViewMode === 'raw' ? 'is-active' : ''}`}
              onClick={() => setXfaViewMode('raw')}
            >
              Raw PDF Pages
            </button>
          </div>
        </div>
      )}

      {showingPdfPages && (
        <PdfOverlayBar
          activeTool={activeOverlayTool}
          onToolChange={onOverlayToolChange}
          defaultStyle={overlayDefaultStyle}
          onDefaultStyleChange={onOverlayDefaultStyleChange}
          selectedOverlay={selectedOverlay}
          onUpdateSelected={(patch) => {
            if (selectedOverlay) {
              onUpdateOverlay(selectedOverlay.id, patch, { recordHistory: true });
            }
          }}
          onDuplicateSelected={() => {
            if (selectedOverlay) onDuplicateOverlay(selectedOverlay.id);
          }}
          onDeleteSelected={() => {
            if (selectedOverlay) onDeleteOverlay(selectedOverlay.id);
          }}
          overlayCount={overlays.length}
        />
      )}

      {inspection.hasSignatures && (dirtyFields.size > 0 || overlays.length > 0) && (
        <div className="orb-banner warning" role="status">
          <span>
            Edits made on a signed PDF. Saving an editable PDF appends an incremental update that
            preserves original signature bytes while marking post-signing changes.
          </span>
        </div>
      )}

      {renderError && showingPdfPages && (
        <div className="orb-banner danger" role="alert">
          <span>PDF renderer error: {renderError}</span>
        </div>
      )}

      {isDynamicXfa && xfaViewMode === 'form' && inspection.xfaForm ? (
        <XfaFormWorkspace
          xfaForm={inspection.xfaForm}
          documentTitle={inspection.title}
          zoom={zoom}
          formValues={formValues}
          dirtyFields={dirtyFields}
          highlightFields={highlightFields}
          activeFieldName={activeFieldName}
          onFieldChange={onFieldChange}
          onActiveFieldChange={onActiveFieldChange}
        />
      ) : (
        <div ref={scrollRef} className="orb-pdf-scroll">
          {rendererVersion > 0 &&
            inspection.pages.map((metrics) => (
              <PdfPageView
                key={`${metrics.pageIndex}-${rendererVersion}`}
                renderer={rendererRef.current!}
                rendererVersion={rendererVersion}
                metrics={metrics}
                scale={scale}
                fields={fieldsByPage.get(metrics.pageIndex) ?? []}
                overlays={overlaysByPage.get(metrics.pageIndex) ?? []}
                activeOverlayTool={activeOverlayTool}
                selectedOverlayId={selectedOverlayId}
                overlayDefaultStyle={overlayDefaultStyle}
                onSelectOverlay={onSelectOverlay}
                onAddOverlay={onAddOverlay}
                onUpdateOverlay={onUpdateOverlay}
                signatures={inspection.signatures}
                formValues={formValues}
                dirtyFields={dirtyFields}
                highlightFields={highlightFields}
                activeFieldName={activeFieldName}
                onFieldChange={onFieldChange}
                onActiveFieldChange={onActiveFieldChange}
                onSelectSignature={onSelectSignature}
                registerPageEl={registerPageEl}
              />
            ))}
        </div>
      )}
    </>
  );
};
