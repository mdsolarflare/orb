import React, { useMemo, useState } from 'react';
import type {
  FormFieldValue,
  OpenedDocument,
  PdfExportMode,
  PdfOverlay,
  PdfSignatureReport,
} from '../types';
import {
  formatFormFieldValue,
  groupInspectionFormFields,
  isDynamicXfaInspection,
  isFormValueEmpty,
  summarizeFormProgress,
} from '../utils/pdfForms';
import { overlayKindLabel, overlaySummaryText } from '../utils/pdfOverlays';
import {
  DownloadIcon,
  RedoIcon,
  ShieldAlertIcon,
  ShieldCheckIcon,
  UndoIcon,
} from './Icons';

interface InspectorSidebarProps {
  document: OpenedDocument;
  activeTab: 'signatures' | 'forms';
  onTabChange: (tab: 'signatures' | 'forms') => void;
  formValues: Record<string, FormFieldValue>;
  dirtyFields: Set<string>;
  activeFieldName?: string | null;
  highlightFields?: boolean;
  onToggleHighlightFields?: () => void;
  overlays?: PdfOverlay[];
  overlaysDirty?: boolean;
  selectedOverlayId?: string | null;
  onFocusOverlay?: (overlayId: string, pageIndex: number) => void;
  onDeleteOverlay?: (overlayId: string) => void;
  canUndoForms?: boolean;
  canRedoForms?: boolean;
  onUndoForms?: () => void;
  onRedoForms?: () => void;
  onRevertField?: (fieldName: string) => void;
  onFocusField?: (fieldId: string, pageIndex: number) => void;
  trustedRootsPem: string[];
  onAddTrustedRoot: (pem: string) => void;
  onClearTrustedRoots: () => void;
  onJumpToPage: (pageIndex: number) => void;
  onResetFormEdits: () => void;
  onExportPdf: (mode?: PdfExportMode) => void;
  exportBusy: boolean;
}

function integrityBadge(sig: PdfSignatureReport): { cls: string; label: string } {
  switch (sig.integrity) {
    case 'valid':
      return { cls: 'positive', label: 'Integrity Valid' };
    case 'invalid':
      return { cls: 'danger', label: 'Tampered / Invalid' };
    case 'unsupportedAlgorithm':
      return { cls: 'warning', label: 'Unsupported Alg' };
    default:
      return { cls: 'danger', label: 'Parse Error' };
  }
}

function coverageBadge(sig: PdfSignatureReport): { cls: string; label: string } {
  switch (sig.coverage) {
    case 'fullDocument':
      return { cls: 'positive', label: 'Full Document' };
    case 'incrementalUpdatesAfterSigning':
      return { cls: 'warning', label: 'Modified After Signing' };
    default:
      return { cls: 'danger', label: 'Invalid ByteRange' };
  }
}

function trustBadge(sig: PdfSignatureReport): { cls: string; label: string } {
  switch (sig.trust.status) {
    case 'trustedByUserRoot':
      return { cls: 'positive', label: 'Trusted Root' };
    case 'selfSigned':
      return { cls: 'warning', label: 'Self-Signed' };
    case 'unverifiedIssuer':
      return { cls: 'warning', label: 'Issuer Unverified' };
    default:
      return { cls: 'danger', label: 'Invalid Cert' };
  }
}

export const InspectorSidebar: React.FC<InspectorSidebarProps> = ({
  document: doc,
  activeTab,
  onTabChange,
  formValues,
  dirtyFields,
  activeFieldName = null,
  highlightFields = true,
  onToggleHighlightFields,
  overlays = [],
  overlaysDirty = false,
  selectedOverlayId = null,
  onFocusOverlay,
  onDeleteOverlay,
  canUndoForms = false,
  canRedoForms = false,
  onUndoForms,
  onRedoForms,
  onRevertField,
  onFocusField,
  trustedRootsPem,
  onAddTrustedRoot,
  onClearTrustedRoots,
  onJumpToPage,
  onResetFormEdits,
  onExportPdf,
  exportBusy,
}) => {
  const [pemDraft, setPemDraft] = useState('');
  const [expandedCertId, setExpandedCertId] = useState<string | null>(null);
  const [fieldFilter, setFieldFilter] = useState('');

  const isDynamicXfa = doc.kind === 'pdf' && isDynamicXfaInspection(doc.inspection);

  const logicalFields = useMemo(
    () => (doc.kind === 'pdf' ? groupInspectionFormFields(doc.inspection) : []),
    [doc],
  );

  const summary = useMemo(
    () => summarizeFormProgress(logicalFields, formValues, dirtyFields),
    [logicalFields, formValues, dirtyFields],
  );

  const filteredFields = useMemo(() => {
    const q = fieldFilter.trim().toLowerCase();
    if (!q) return logicalFields;
    return logicalFields.filter(
      (f) =>
        f.name.toLowerCase().includes(q) ||
        f.label.toLowerCase().includes(q) ||
        f.fieldType.toLowerCase().includes(q) ||
        (f.sectionTitle?.toLowerCase().includes(q) ?? false),
    );
  }, [logicalFields, fieldFilter]);

  if (doc.kind !== 'pdf') {
    const diagnostics = doc.ir.metadata.diagnostics;
    return (
      <aside className="orb-inspector" aria-label="Document inspector">
        <div className="orb-panel-header">
          <span>Document Inspector</span>
        </div>
        <div className="orb-panel-scroll">
          <div className="orb-sig-card">
            <div className="orb-sig-name">Canonical IR v{doc.ir.version}</div>
            <div className="orb-sig-sub">
              Source: <strong>{doc.ir.sourceFormat.toUpperCase()}</strong>
            </div>
            <div className="orb-sig-row">
              <span className="orb-sig-row-label">Structure</span>
              <span>
                {doc.ir.blocks.length} blocks · {doc.ir.outline.length} outline entries ·{' '}
                {doc.ir.assets.length} embedded media
              </span>
            </div>
            <div className="orb-sig-row">
              <span className="orb-sig-row-label">Long-Term Archival Export</span>
              <span>
                Export edits as standards-compliant OOXML (.docx) or plain-text Markdown (.md)
                without mutating the original archive.
              </span>
            </div>
          </div>

          {diagnostics.length > 0 && (
            <div className="orb-diag-list">
              {diagnostics.map((d, idx) => (
                <div key={`${d.code}-${idx}`} className={`orb-diag-card ${d.severity}`}>
                  <span className="orb-diag-code">{d.code}</span>
                  {d.message}
                </div>
              ))}
            </div>
          )}
        </div>
      </aside>
    );
  }

  const { signatures } = doc.inspection;

  return (
    <aside className="orb-inspector" aria-label="PDF signatures and forms inspector">
      <div className="orb-tabs" role="tablist">
        <button
          id="orb-inspector-tab-signatures"
          type="button"
          role="tab"
          aria-selected={activeTab === 'signatures'}
          className={`orb-tab ${activeTab === 'signatures' ? 'is-active' : ''}`}
          onClick={() => onTabChange('signatures')}
        >
          Signatures ({signatures.length})
        </button>
        <button
          id="orb-inspector-tab-forms"
          type="button"
          role="tab"
          aria-selected={activeTab === 'forms'}
          className={`orb-tab ${activeTab === 'forms' ? 'is-active' : ''}`}
          onClick={() => onTabChange('forms')}
        >
          Forms ({logicalFields.length + overlays.length})
        </button>
      </div>

      <div className="orb-panel-scroll">
        {activeTab === 'signatures' && (
          <>
            {signatures.length === 0 ? (
              <p className="orb-empty-note">No digital signatures found in this PDF.</p>
            ) : (
              signatures.map((sig) => {
                const integ = integrityBadge(sig);
                const cov = coverageBadge(sig);
                const trust = trustBadge(sig);
                const cert = sig.signerCertificate;
                const certOpen = expandedCertId === sig.id;

                return (
                  <section key={sig.id} className="orb-sig-card" aria-label={sig.fieldName}>
                    <div className="orb-sig-header">
                      <div>
                        <div className="orb-sig-name">
                          {sig.signerName ?? sig.fieldName}
                        </div>
                        <div className="orb-sig-sub">
                          Field: {sig.fieldName}
                          {sig.pageIndex !== null && sig.pageIndex !== undefined
                            ? ` · Page ${sig.pageIndex + 1}`
                            : ''}
                        </div>
                      </div>
                      <span className={`orb-badge ${integ.cls}`}>
                        {sig.integrity === 'valid' ? (
                          <ShieldCheckIcon size={12} />
                        ) : (
                          <ShieldAlertIcon size={12} />
                        )}
                        {integ.label}
                      </span>
                    </div>

                    <div className="orb-sig-row">
                      <span className="orb-sig-row-label">1. Cryptographic Integrity</span>
                      <span>{sig.integrityDetail}</span>
                    </div>

                    <div className="orb-sig-row">
                      <span className="orb-sig-row-label">2. Document Coverage</span>
                      <div>
                        <span className={`orb-badge ${cov.cls}`}>{cov.label}</span>
                      </div>
                      <span>{sig.coverageDetail}</span>
                    </div>

                    <div className="orb-sig-row">
                      <span className="orb-sig-row-label">3. Certificate Trust</span>
                      <div>
                        <span className={`orb-badge ${trust.cls}`}>{trust.label}</span>
                      </div>
                      <span>{sig.trust.detail}</span>
                    </div>

                    {(sig.reason || sig.location || sig.signingTime || sig.subFilter) && (
                      <div className="orb-sig-row">
                        <span className="orb-sig-row-label">Attestation Metadata</span>
                        {sig.reason && <div>Reason: {sig.reason}</div>}
                        {sig.location && <div>Location: {sig.location}</div>}
                        {sig.signingTime && <div>Signed: {sig.signingTime}</div>}
                        {sig.subFilter && <div>SubFilter: {sig.subFilter}</div>}
                        {sig.digestAlgorithm && sig.signatureAlgorithm && (
                          <div>
                            Algorithms: {sig.digestAlgorithm} / {sig.signatureAlgorithm}
                          </div>
                        )}
                      </div>
                    )}

                    {cert && (
                      <div className="orb-sig-row">
                        <div className="orb-flex-between">
                          <span className="orb-sig-row-label">X.509 Certificate</span>
                          <button
                            type="button"
                            className="orb-btn ghost"
                            onClick={() => setExpandedCertId(certOpen ? null : sig.id)}
                          >
                            {certOpen ? 'Hide Details' : 'Inspect Cert'}
                          </button>
                        </div>
                        {certOpen && (
                          <>
                            <div className="orb-mono-block">
                              <div>Subject: {cert.subject}</div>
                              <div>Issuer: {cert.issuer}</div>
                              <div>Serial: {cert.serialHex}</div>
                              <div>Valid: {cert.notBefore} → {cert.notAfter}</div>
                              <div>Key: {cert.keyAlgorithm}</div>
                              <div>SHA-256: {cert.sha256Fingerprint}</div>
                            </div>
                            {sig.trust.status !== 'trustedByUserRoot' && cert.pem && (
                              <button
                                id={`orb-trust-cert-${sig.id}`}
                                type="button"
                                className="orb-btn"
                                onClick={() => onAddTrustedRoot(cert.pem)}
                              >
                                Trust This Certificate (Session)
                              </button>
                            )}
                          </>
                        )}
                      </div>
                    )}
                  </section>
                );
              })
            )}

            <div className="orb-sig-card">
              <div className="orb-sig-name">Trusted Root CA Store (Web Session)</div>
              <div className="orb-sig-sub">
                Browser WASM cannot read OS certificate stores. Paste a PEM root certificate
                below to verify chains locally ({trustedRootsPem.length} loaded).
              </div>
              <textarea
                id="orb-pem-input"
                className="orb-pem-box"
                placeholder="-----BEGIN CERTIFICATE-----&#10;...&#10;-----END CERTIFICATE-----"
                value={pemDraft}
                onChange={(e) => setPemDraft(e.target.value)}
              />
              <div className="orb-btn-row">
                <button
                  id="orb-add-root-btn"
                  type="button"
                  className="orb-btn"
                  disabled={!pemDraft.includes('BEGIN CERTIFICATE')}
                  onClick={() => {
                    onAddTrustedRoot(pemDraft);
                    setPemDraft('');
                  }}
                >
                  Add Trusted PEM
                </button>
                {trustedRootsPem.length > 0 && (
                  <button
                    type="button"
                    className="orb-btn ghost"
                    onClick={onClearTrustedRoots}
                  >
                    Clear ({trustedRootsPem.length})
                  </button>
                )}
              </div>
            </div>
          </>
        )}

        {activeTab === 'forms' && (
          <>
            <div className="orb-sig-card orb-form-summary-card">
              <div className="orb-flex-between">
                <span className="orb-sig-name">
                  {logicalFields.length > 0 ? 'Form Progress' : 'Fill & Overlay'}
                </span>
                <span className="orb-counter">
                  {logicalFields.length > 0
                    ? `${summary.filled} / ${summary.total} filled`
                    : `${overlays.length} overlay${overlays.length === 1 ? '' : 's'}`}
                </span>
              </div>

              {logicalFields.length === 0 && (
                <div className="orb-sig-sub" style={{ whiteSpace: 'normal' }}>
                  No fillable AcroForm or XFA fields detected. Use the Fill &amp; Overlay bar above
                  the PDF to place text, dates, checkmarks, crosses, dots, or whiteout anywhere on a
                  page.
                </div>
              )}

              <div className="orb-form-badges">
                {isDynamicXfa && <span className="orb-badge positive">Dynamic XFA</span>}
                {logicalFields.length === 0 && (
                  <span className="orb-badge positive">Freeform Fill</span>
                )}
                {(summary.dirtyCount > 0 || overlaysDirty) && (
                  <span className="orb-badge warning">
                    {summary.dirtyCount > 0 && overlaysDirty
                      ? `${summary.dirtyCount} fields + overlays unsaved`
                      : summary.dirtyCount > 0
                        ? `${summary.dirtyCount} unsaved`
                        : 'Overlays unsaved'}
                  </span>
                )}
                {summary.requiredTotal > 0 && (
                  <span
                    className={`orb-badge ${summary.requiredMissing > 0 ? 'warning' : 'positive'}`}
                  >
                    {summary.requiredMissing > 0
                      ? `${summary.requiredMissing} required missing`
                      : 'All required filled'}
                  </span>
                )}
              </div>

              <div className="orb-form-export-stack">
                <button
                  id="orb-inspector-export-editable-btn"
                  type="button"
                  className="orb-btn primary"
                  disabled={exportBusy}
                  onClick={() => onExportPdf('incremental')}
                >
                  <DownloadIcon />
                  <span>Save Editable PDF</span>
                </button>
                <button
                  id="orb-inspector-export-flattened-btn"
                  type="button"
                  className="orb-btn"
                  disabled={exportBusy}
                  onClick={() => onExportPdf('flattened')}
                  title={
                    isDynamicXfa
                      ? 'Render filled Dynamic XFA form into a standalone multi-page standard PDF readable in any viewer'
                      : 'Bake filled form values and overlays into page content so they are permanent across all PDF viewers'
                  }
                >
                  <DownloadIcon />
                  <span>Export Flattened PDF</span>
                </button>
              </div>

              <div className="orb-form-action-bar">
                {onUndoForms && (
                  <button
                    id="orb-form-undo-btn"
                    type="button"
                    className="orb-btn icon-only ghost"
                    disabled={!canUndoForms}
                    onClick={onUndoForms}
                    title="Undo PDF edit"
                    aria-label="Undo PDF edit"
                  >
                    <UndoIcon />
                  </button>
                )}
                {onRedoForms && (
                  <button
                    id="orb-form-redo-btn"
                    type="button"
                    className="orb-btn icon-only ghost"
                    disabled={!canRedoForms}
                    onClick={onRedoForms}
                    title="Redo PDF edit"
                    aria-label="Redo PDF edit"
                  >
                    <RedoIcon />
                  </button>
                )}
                <button
                  id="orb-form-reset-all-btn"
                  type="button"
                  className="orb-btn ghost"
                  disabled={dirtyFields.size === 0 && !overlaysDirty}
                  onClick={onResetFormEdits}
                >
                  Reset All
                </button>
                {logicalFields.length > 0 && onToggleHighlightFields && (
                  <button
                    id="orb-form-highlight-toggle"
                    type="button"
                    className={`orb-btn ghost ${highlightFields ? 'active' : ''}`}
                    aria-pressed={highlightFields}
                    onClick={onToggleHighlightFields}
                    title="Toggle interactive form field highlights"
                  >
                    Highlights
                  </button>
                )}
              </div>
            </div>

            {logicalFields.length > 4 && (
              <div className="orb-form-filter-wrap">
                <input
                  id="orb-form-field-filter"
                  type="search"
                  className="orb-form-filter-input"
                  placeholder="Filter fields by name, section, or type…"
                  value={fieldFilter}
                  onChange={(e) => setFieldFilter(e.target.value)}
                  aria-label="Filter form fields"
                />
              </div>
            )}

            {logicalFields.length > 0 &&
              (filteredFields.length === 0 ? (
                <p className="orb-empty-note">No fields match &ldquo;{fieldFilter}&rdquo;.</p>
              ) : (
                filteredFields.map((lf) => {
                  const isDirty = dirtyFields.has(lf.name);
                  const isActive = activeFieldName === lf.name;
                  const val = formValues[lf.name] ?? lf.primaryField.value;
                  const missingReq = lf.required && isFormValueEmpty(val);
                  const displayVal = formatFormFieldValue(lf.primaryField, val, lf.widgets);
                  const locationLabel = lf.isXfa
                    ? lf.sectionTitle || 'XFA'
                    : `p.${lf.pageIndex + 1}`;
                  return (
                    <div
                      key={lf.name}
                      className={`orb-form-list-item ${isActive ? 'is-active' : ''}`}
                    >
                      <div className="orb-form-item-meta">
                        <div className="orb-form-item-title">
                          <span title={lf.name}>{lf.label}</span>
                          {isDirty && <span className="orb-badge warning">Edited</span>}
                          {missingReq && <span className="orb-badge danger">Required</span>}
                          {lf.readOnly && <span className="orb-badge neutral">Read-only</span>}
                        </div>
                        <div className="orb-sig-sub">
                          {lf.fieldType}
                          {lf.primaryField.comb ? ' (comb)' : ''}
                          {lf.primaryField.multiSelect ? ' (multi)' : ''} · {locationLabel} ·{' '}
                          {displayVal}
                        </div>
                      </div>
                      <div className="orb-form-item-actions">
                        {isDirty && onRevertField && (
                          <button
                            type="button"
                            className="orb-btn ghost"
                            onClick={() => onRevertField(lf.name)}
                            title={`Revert ${lf.label}`}
                          >
                            Revert
                          </button>
                        )}
                        <button
                          type="button"
                          className="orb-btn ghost"
                          onClick={() => {
                            if (onFocusField) {
                              onFocusField(lf.primaryField.id, lf.pageIndex);
                            } else {
                              onJumpToPage(lf.pageIndex);
                            }
                          }}
                        >
                          Go
                        </button>
                      </div>
                    </div>
                  );
                })
              ))}

            {overlays.length > 0 && (
              <>
                <div className="orb-inspector-section-heading">
                  Placed Overlays ({overlays.length})
                </div>
                {overlays.map((ov) => {
                  const isSelected = selectedOverlayId === ov.id;
                  return (
                    <div
                      key={ov.id}
                      className={`orb-form-list-item ${isSelected ? 'is-active' : ''}`}
                    >
                      <div className="orb-form-item-meta">
                        <div className="orb-form-item-title">
                          <span>{overlaySummaryText(ov)}</span>
                        </div>
                        <div className="orb-sig-sub">
                          {overlayKindLabel(ov.kind)} · p.{ov.pageIndex + 1}
                          {ov.kind === 'text' ? ` · ${Math.round(ov.fontSize)}pt` : ''}
                        </div>
                      </div>
                      <div className="orb-form-item-actions">
                        {onDeleteOverlay && (
                          <button
                            type="button"
                            className="orb-btn ghost"
                            onClick={() => onDeleteOverlay(ov.id)}
                            title="Delete overlay"
                          >
                            Del
                          </button>
                        )}
                        <button
                          type="button"
                          className="orb-btn ghost"
                          onClick={() => {
                            if (onFocusOverlay) {
                              onFocusOverlay(ov.id, ov.pageIndex);
                            } else {
                              onJumpToPage(ov.pageIndex);
                            }
                          }}
                        >
                          Go
                        </button>
                      </div>
                    </div>
                  );
                })}
              </>
            )}
          </>
        )}
      </div>
    </aside>
  );
};
