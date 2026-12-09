import React, { useMemo } from 'react';
import type { FormFieldValue, XfaField, XfaFormDocument } from '../types';
import { isFormValueEmpty, resolveChoiceOptions } from '../utils/pdfForms';

interface XfaFormWorkspaceProps {
  xfaForm: XfaFormDocument;
  documentTitle?: string | null;
  zoom: number;
  formValues: Record<string, FormFieldValue>;
  dirtyFields: Set<string>;
  highlightFields: boolean;
  activeFieldName: string | null;
  onFieldChange: (fieldName: string, value: FormFieldValue) => void;
  onActiveFieldChange: (fieldName: string | null) => void;
}

export const XfaFormWorkspace: React.FC<XfaFormWorkspaceProps> = ({
  xfaForm,
  documentTitle,
  zoom,
  formValues,
  dirtyFields,
  highlightFields,
  activeFieldName,
  onFieldChange,
  onActiveFieldChange,
}) => {
  const fieldById = useMemo(() => {
    const map = new Map<string, XfaField>();
    for (const f of xfaForm.fields) {
      map.set(f.id, f);
    }
    return map;
  }, [xfaForm.fields]);

  const sheetTitle = xfaForm.title?.trim() || documentTitle?.trim() || 'Dynamic XFA Form';
  const fillableCount = useMemo(
    () => xfaForm.fields.filter((f) => f.fieldType !== 'signature').length,
    [xfaForm.fields],
  );

  const clampedZoom = Math.max(0.75, Math.min(1.6, zoom));
  const sheetWidth = Math.round(780 * clampedZoom);

  const renderField = (field: XfaField) => {
    const curVal = formValues[field.name] ?? field.value;
    const isDirty = dirtyFields.has(field.name);
    const isActive = activeFieldName === field.name;
    const missingReq = field.required && isFormValueEmpty(curVal);
    const domId = `pdf-field-${field.id}`;
    const showHelper =
      field.tooltip &&
      field.tooltip.trim().length > 0 &&
      field.tooltip.trim().toLowerCase() !== field.label.trim().toLowerCase();

    const fieldRowCls = [
      'orb-xfa-field',
      isDirty ? 'is-dirty' : '',
      isActive ? 'is-active' : '',
      highlightFields ? 'is-highlighted' : '',
      missingReq ? 'is-missing-req' : '',
      field.readOnly ? 'is-readonly' : '',
    ]
      .filter(Boolean)
      .join(' ');

    if (field.fieldType === 'signature') {
      return (
        <div key={field.id} className={fieldRowCls}>
          <div className="orb-xfa-label-row">
            <span className="orb-xfa-label">{field.label}</span>
            <span className="orb-badge neutral">Signature</span>
          </div>
          <div className="orb-xfa-signature-box">
            Digital signature field (read-only in interactive XFA editor)
          </div>
        </div>
      );
    }

    if (field.fieldType === 'checkbox') {
      const checked = curVal.kind === 'bool' ? curVal.value : false;
      return (
        <div key={field.id} className={fieldRowCls}>
          <label className="orb-xfa-checkbox-row" htmlFor={domId}>
            <input
              id={domId}
              type="checkbox"
              className="orb-xfa-checkbox"
              checked={checked}
              disabled={field.readOnly}
              onFocus={() => onActiveFieldChange(field.name)}
              onBlur={() => onActiveFieldChange(null)}
              onChange={(e) =>
                onFieldChange(field.name, { kind: 'bool', value: e.target.checked })
              }
            />
            <span className="orb-xfa-checkbox-label">
              {field.label}
              {field.required && <span className="orb-xfa-req">*</span>}
            </span>
            {isDirty && <span className="orb-badge warning">Edited</span>}
          </label>
          {showHelper && <div className="orb-xfa-helper">{field.tooltip}</div>}
        </div>
      );
    }

    if (field.fieldType === 'radio') {
      const selected = curVal.kind === 'choice' ? curVal.value : '';
      return (
        <fieldset key={field.id} className={`${fieldRowCls} orb-xfa-fieldset`}>
          <legend className="orb-xfa-label-row">
            <span className="orb-xfa-label">
              {field.label}
              {field.required && <span className="orb-xfa-req">*</span>}
            </span>
            {isDirty && <span className="orb-badge warning">Edited</span>}
            {!field.readOnly && !field.required && selected && (
              <button
                type="button"
                className="orb-btn ghost orb-xfa-clear-btn"
                onClick={() => onFieldChange(field.name, { kind: 'choice', value: '' })}
              >
                Clear
              </button>
            )}
          </legend>
          <div className="orb-xfa-radio-group">
            {field.choiceOptions.map((opt, idx) => {
              const optId = idx === 0 ? domId : `${domId}-opt-${idx}`;
              const isChecked =
                selected !== '' &&
                (selected === opt.exportValue || selected === opt.label);
              return (
                <label key={`${opt.exportValue}-${idx}`} className="orb-xfa-radio-option" htmlFor={optId}>
                  <input
                    id={optId}
                    type="radio"
                    name={`xfa-radio-${field.id}`}
                    value={opt.exportValue}
                    checked={isChecked}
                    disabled={field.readOnly}
                    onFocus={() => onActiveFieldChange(field.name)}
                    onBlur={() => onActiveFieldChange(null)}
                    onChange={() =>
                      onFieldChange(field.name, {
                        kind: 'choice',
                        value: opt.exportValue,
                      })
                    }
                  />
                  <span>{opt.label}</span>
                </label>
              );
            })}
          </div>
          {showHelper && <div className="orb-xfa-helper">{field.tooltip}</div>}
        </fieldset>
      );
    }

    if (field.fieldType === 'dropdown') {
      const selected = curVal.kind === 'choice' ? curVal.value : '';
      const opts = resolveChoiceOptions(
        { choiceOptions: field.choiceOptions, options: [] },
        selected,
      );
      const listId = `xfa-datalist-${field.id}`;

      return (
        <div key={field.id} className={fieldRowCls}>
          <div className="orb-xfa-label-row">
            <label className="orb-xfa-label" htmlFor={domId}>
              {field.label}
              {field.required && <span className="orb-xfa-req">*</span>}
            </label>
            {isDirty && <span className="orb-badge warning">Edited</span>}
            {field.readOnly && <span className="orb-badge neutral">Read-only</span>}
          </div>
          {field.editable ? (
            <>
              <input
                id={domId}
                type="text"
                list={listId}
                className="orb-xfa-input"
                value={selected}
                readOnly={field.readOnly}
                style={{ textAlign: field.alignment }}
                onFocus={() => onActiveFieldChange(field.name)}
                onBlur={() => onActiveFieldChange(null)}
                onChange={(e) =>
                  onFieldChange(field.name, { kind: 'choice', value: e.target.value })
                }
              />
              <datalist id={listId}>
                {opts.map((opt) => (
                  <option key={opt.exportValue} value={opt.exportValue}>
                    {opt.label}
                  </option>
                ))}
              </datalist>
            </>
          ) : (
            <select
              id={domId}
              className="orb-xfa-select"
              value={selected}
              disabled={field.readOnly}
              onFocus={() => onActiveFieldChange(field.name)}
              onBlur={() => onActiveFieldChange(null)}
              onChange={(e) =>
                onFieldChange(field.name, { kind: 'choice', value: e.target.value })
              }
            >
              <option value="">Select an option…</option>
              {opts.map((opt) => (
                <option key={opt.exportValue} value={opt.exportValue}>
                  {opt.label}
                </option>
              ))}
            </select>
          )}
          {showHelper && <div className="orb-xfa-helper">{field.tooltip}</div>}
        </div>
      );
    }

    if (field.fieldType === 'listbox') {
      const selectedArr =
        curVal.kind === 'multiChoice'
          ? curVal.value
          : curVal.kind === 'choice' && curVal.value
            ? [curVal.value]
            : [];
      const opts = resolveChoiceOptions(
        { choiceOptions: field.choiceOptions, options: [] },
        selectedArr,
      );

      return (
        <div key={field.id} className={fieldRowCls}>
          <div className="orb-xfa-label-row">
            <label className="orb-xfa-label" htmlFor={domId}>
              {field.label}
              {field.required && <span className="orb-xfa-req">*</span>}
            </label>
            {field.multiSelect && <span className="orb-counter">Multi-select</span>}
            {isDirty && <span className="orb-badge warning">Edited</span>}
          </div>
          <select
            id={domId}
            className="orb-xfa-listbox"
            multiple={field.multiSelect}
            size={Math.min(6, Math.max(3, opts.length))}
            value={field.multiSelect ? selectedArr : (selectedArr[0] ?? '')}
            disabled={field.readOnly}
            onFocus={() => onActiveFieldChange(field.name)}
            onBlur={() => onActiveFieldChange(null)}
            onChange={(e) => {
              if (field.multiSelect) {
                const picked = Array.from(e.target.selectedOptions).map((o) => o.value);
                onFieldChange(field.name, { kind: 'multiChoice', value: picked });
              } else {
                onFieldChange(field.name, { kind: 'choice', value: e.target.value });
              }
            }}
          >
            {opts.map((opt) => (
              <option key={opt.exportValue} value={opt.exportValue}>
                {opt.label}
              </option>
            ))}
          </select>
          {showHelper && <div className="orb-xfa-helper">{field.tooltip}</div>}
        </div>
      );
    }

    // Text / Date / Numeric / Password / Comb / Multiline
    const textVal = curVal.kind === 'text' ? curVal.value : '';
    const placeholder =
      field.inputHint === 'date'
        ? 'YYYY-MM-DD'
        : field.inputHint === 'number'
          ? '0'
          : undefined;

    return (
      <div key={field.id} className={fieldRowCls}>
        <div className="orb-xfa-label-row">
          <label className="orb-xfa-label" htmlFor={domId}>
            {field.label}
            {field.required && <span className="orb-xfa-req">*</span>}
          </label>
          {field.maxLen && (
            <span className="orb-counter">
              {textVal.length}/{field.maxLen}
            </span>
          )}
          {isDirty && <span className="orb-badge warning">Edited</span>}
          {field.readOnly && <span className="orb-badge neutral">Read-only</span>}
        </div>
        {field.multiline ? (
          <textarea
            id={domId}
            className="orb-xfa-textarea"
            rows={4}
            value={textVal}
            readOnly={field.readOnly}
            maxLength={field.maxLen ?? undefined}
            style={{ textAlign: field.alignment }}
            onFocus={() => onActiveFieldChange(field.name)}
            onBlur={() => onActiveFieldChange(null)}
            onChange={(e) =>
              onFieldChange(field.name, { kind: 'text', value: e.target.value })
            }
          />
        ) : (
          <input
            id={domId}
            type={field.password ? 'password' : 'text'}
            inputMode={field.inputHint === 'number' ? 'decimal' : undefined}
            placeholder={placeholder}
            className={`orb-xfa-input ${field.comb ? 'is-comb' : ''}`}
            value={textVal}
            readOnly={field.readOnly}
            maxLength={field.maxLen ?? undefined}
            style={{ textAlign: field.alignment }}
            onFocus={() => onActiveFieldChange(field.name)}
            onBlur={() => onActiveFieldChange(null)}
            onChange={(e) =>
              onFieldChange(field.name, { kind: 'text', value: e.target.value })
            }
          />
        )}
        {showHelper && <div className="orb-xfa-helper">{field.tooltip}</div>}
      </div>
    );
  };

  return (
    <div className="orb-xfa-scroll">
      <article
        className="orb-xfa-sheet"
        style={{ width: `min(100%, ${sheetWidth}px)` }}
        aria-label={sheetTitle}
      >
        <header className="orb-xfa-header">
          <div className="orb-xfa-header-top">
            <h1 className="orb-xfa-title">{sheetTitle}</h1>
            <span className="orb-badge positive">
              Dynamic XFA{xfaForm.xfaVersion ? ` ${xfaForm.xfaVersion}` : ''}
            </span>
          </div>
          <p className="orb-xfa-subtitle">
            {xfaForm.sections.length} section{xfaForm.sections.length === 1 ? '' : 's'} ·{' '}
            {fillableCount} field{fillableCount === 1 ? '' : 's'} · Save Editable PDF updates the
            embedded XFA datasets incrementally; Export Flattened PDF renders a standalone standard
            PDF readable in any viewer.
          </p>
        </header>

        <div className="orb-xfa-sections">
          {xfaForm.sections.map((section) => (
            <section key={section.id} id={section.id} className="orb-xfa-section">
              <h2 className="orb-xfa-section-title">{section.title}</h2>
              <div className="orb-xfa-items">
                {section.items.map((item, idx) => {
                  switch (item.kind) {
                    case 'heading':
                      if (item.level <= 1) {
                        return (
                          <h2 key={idx} className="orb-xfa-item-heading level-1">
                            {item.text}
                          </h2>
                        );
                      }
                      if (item.level === 2) {
                        return (
                          <h3 key={idx} className="orb-xfa-item-heading level-2">
                            {item.text}
                          </h3>
                        );
                      }
                      return (
                        <h4 key={idx} className="orb-xfa-item-heading level-3">
                          {item.text}
                        </h4>
                      );
                    case 'text':
                      return (
                        <p key={idx} className="orb-xfa-item-text">
                          {item.text}
                        </p>
                      );
                    case 'divider':
                      return <hr key={idx} className="orb-xfa-divider" />;
                    case 'fieldRef': {
                      const field = fieldById.get(item.fieldId);
                      return field ? renderField(field) : null;
                    }
                  }
                })}
              </div>
            </section>
          ))}
        </div>
      </article>
    </div>
  );
};
