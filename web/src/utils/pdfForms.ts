import type {
  FormChoiceOption,
  FormFieldType,
  FormFieldValue,
  PdfFormField,
  PdfInspection,
  XfaField,
} from '../types';

export interface LogicalFormField {
  name: string;
  label: string;
  fieldType: FormFieldType;
  primaryField: PdfFormField;
  widgets: PdfFormField[];
  pageIndex: number;
  required: boolean;
  readOnly: boolean;
  optionLabels: string[];
  isXfa?: boolean;
  sectionTitle?: string;
}

export interface PdfFormSummary {
  total: number;
  fillable: number;
  filled: number;
  requiredTotal: number;
  requiredMissing: number;
  dirtyCount: number;
}

export function isDynamicXfaInspection(inspection: PdfInspection): boolean {
  return Boolean(
    inspection.xfaForm &&
      inspection.xfaForm.kind === 'dynamic' &&
      inspection.xfaForm.fields.length > 0,
  );
}

export function formValuesEqual(
  a: FormFieldValue | undefined,
  b: FormFieldValue | undefined,
): boolean {
  if (!a && !b) return true;
  if (!a || !b) return false;
  if (a.kind !== b.kind) return false;
  switch (a.kind) {
    case 'none':
      return true;
    case 'text':
    case 'choice':
      return a.value === (b as typeof a).value;
    case 'bool':
      return a.value === (b as typeof a).value;
    case 'multiChoice': {
      const other = (b as typeof a).value;
      if (a.value.length !== other.length) return false;
      const setB = new Set(other);
      return a.value.every((v) => setB.has(v));
    }
  }
}

export function isFormValueEmpty(val: FormFieldValue | undefined): boolean {
  if (!val || val.kind === 'none') return true;
  if (val.kind === 'bool') return !val.value;
  if (val.kind === 'text') return val.value.trim().length === 0;
  if (val.kind === 'choice') {
    const trimmed = val.value.trim();
    return trimmed.length === 0 || trimmed.toLowerCase() === 'off';
  }
  return val.value.length === 0;
}

export function buildInitialFormValues(
  fields: PdfFormField[],
): Record<string, FormFieldValue> {
  const map: Record<string, FormFieldValue> = {};
  for (const field of fields) {
    if (field.fieldType === 'signature' || field.fieldType === 'button') continue;
    if (!(field.name in map)) {
      map[field.name] = cloneFormValue(field.value);
    }
  }
  return map;
}

export function buildInitialXfaFormValues(
  fields: XfaField[],
): Record<string, FormFieldValue> {
  const map: Record<string, FormFieldValue> = {};
  for (const field of fields) {
    if (field.fieldType === 'signature' || field.fieldType === 'button') continue;
    if (!(field.name in map)) {
      map[field.name] = cloneFormValue(field.value);
    }
  }
  return map;
}

export function buildInitialInspectionFormValues(
  inspection: PdfInspection,
): Record<string, FormFieldValue> {
  if (isDynamicXfaInspection(inspection) && inspection.xfaForm) {
    return buildInitialXfaFormValues(inspection.xfaForm.fields);
  }
  return buildInitialFormValues(inspection.formFields);
}

export function cloneFormValue(val: FormFieldValue): FormFieldValue {
  if (val.kind === 'multiChoice') {
    return { kind: 'multiChoice', value: [...val.value] };
  }
  return { ...val };
}

export function cloneFormValuesMap(
  values: Record<string, FormFieldValue>,
): Record<string, FormFieldValue> {
  const out: Record<string, FormFieldValue> = {};
  for (const [k, v] of Object.entries(values)) {
    out[k] = cloneFormValue(v);
  }
  return out;
}

export function computeDirtyFields(
  initialValues: Record<string, FormFieldValue>,
  currentValues: Record<string, FormFieldValue>,
): Set<string> {
  const dirty = new Set<string>();
  const allKeys = new Set([...Object.keys(initialValues), ...Object.keys(currentValues)]);
  for (const key of allKeys) {
    if (!formValuesEqual(initialValues[key], currentValues[key])) {
      dirty.add(key);
    }
  }
  return dirty;
}

export function resolveChoiceOptions(
  field: Pick<PdfFormField, 'choiceOptions' | 'options'>,
  currentSelected?: string | string[],
): FormChoiceOption[] {
  const base: FormChoiceOption[] =
    field.choiceOptions && field.choiceOptions.length > 0
      ? field.choiceOptions.map((o) => ({ ...o }))
      : field.options.map((opt) => ({ exportValue: opt, label: opt }));

  const existingExports = new Set(base.map((o) => o.exportValue));
  const selectedList = Array.isArray(currentSelected)
    ? currentSelected
    : currentSelected
      ? [currentSelected]
      : [];

  for (const val of selectedList) {
    if (val && !existingExports.has(val)) {
      const matchedByLabel = base.find((o) => o.label === val);
      if (!matchedByLabel) {
        base.unshift({ exportValue: val, label: val });
        existingExports.add(val);
      }
    }
  }

  return base;
}

export function formatFormFieldValue(
  field: Pick<PdfFormField, 'fieldType' | 'password' | 'choiceOptions' | 'options'>,
  val: FormFieldValue | undefined,
  widgets?: PdfFormField[],
): string {
  if (!val || val.kind === 'none') return '—';
  if (field.password && val.kind === 'text') {
    return val.value.length > 0 ? '•'.repeat(Math.min(val.value.length, 10)) : 'Empty';
  }
  if (val.kind === 'bool') {
    return val.value ? 'Checked' : 'Unchecked';
  }
  if (val.kind === 'text') {
    const trimmed = val.value.trim();
    return trimmed.length > 0 ? trimmed : 'Empty';
  }
  if (val.kind === 'choice') {
    if (!val.value || val.value.toLowerCase() === 'off') return 'Unselected';
    if (
      field.fieldType === 'dropdown' ||
      field.fieldType === 'listbox' ||
      (field.fieldType === 'radio' && field.choiceOptions.length > 0)
    ) {
      const opts = resolveChoiceOptions(field);
      const found = opts.find((o) => o.exportValue === val.value || o.label === val.value);
      return found ? found.label : val.value;
    }
    if (widgets && widgets.length > 0) {
      const matched = widgets.find((w) => w.onState === val.value);
      if (matched?.optionLabel) return matched.optionLabel;
    }
    return val.value;
  }
  if (val.kind === 'multiChoice') {
    if (val.value.length === 0) return 'None selected';
    const opts = resolveChoiceOptions(field);
    return val.value
      .map((v) => {
        const found = opts.find((o) => o.exportValue === v || o.label === v);
        return found ? found.label : v;
      })
      .join(', ');
  }
  return '—';
}

export function groupLogicalFormFields(fields: PdfFormField[]): LogicalFormField[] {
  const byName = new Map<string, LogicalFormField>();
  const ordered: LogicalFormField[] = [];

  for (const field of fields) {
    if (field.hidden || field.fieldType === 'signature' || field.fieldType === 'button') {
      continue;
    }
    const existing = byName.get(field.name);
    if (existing) {
      existing.widgets.push(field);
      existing.required = existing.required || field.required;
      existing.readOnly = existing.readOnly && field.readOnly;
      const optLabel = field.optionLabel ?? field.onState;
      if (optLabel && !existing.optionLabels.includes(optLabel)) {
        existing.optionLabels.push(optLabel);
      }
    } else {
      const optLabel = field.optionLabel ?? field.onState;
      const entry: LogicalFormField = {
        name: field.name,
        label: field.tooltip?.trim() || field.name,
        fieldType: field.fieldType,
        primaryField: field,
        widgets: [field],
        pageIndex: field.pageIndex,
        required: field.required,
        readOnly: field.readOnly,
        optionLabels: optLabel ? [optLabel] : [],
      };
      byName.set(field.name, entry);
      ordered.push(entry);
    }
  }

  return ordered;
}

function xfaFieldToShimPdfField(field: XfaField): PdfFormField {
  return {
    id: field.id,
    objectId: [0, 0],
    parentObjectId: null,
    name: field.name,
    tooltip: field.tooltip ?? field.label,
    fieldType: field.fieldType,
    pageIndex: 0,
    rect: [0, 0, 0, 0],
    value: field.value,
    defaultValue: field.value,
    options: field.choiceOptions.map((o) => o.label),
    choiceOptions: field.choiceOptions,
    onState: field.onValue ?? null,
    optionLabel: field.label,
    multiline: field.multiline,
    password: field.password,
    comb: field.comb,
    editable: field.editable,
    multiSelect: field.multiSelect,
    mutuallyExclusive: false,
    noToggleToOff: false,
    readOnly: field.readOnly,
    required: field.required,
    hidden: false,
    maxLen: field.maxLen ?? null,
    alignment: field.alignment,
    fontSize: null,
  };
}

export function groupInspectionFormFields(inspection: PdfInspection): LogicalFormField[] {
  if (isDynamicXfaInspection(inspection) && inspection.xfaForm) {
    return inspection.xfaForm.fields
      .filter((f) => f.fieldType !== 'signature' && f.fieldType !== 'button')
      .map((field) => {
        const shim = xfaFieldToShimPdfField(field);
        return {
          name: field.name,
          label: field.label,
          fieldType: field.fieldType,
          primaryField: shim,
          widgets: [shim],
          pageIndex: 0,
          required: field.required,
          readOnly: field.readOnly,
          optionLabels: field.choiceOptions.map((o) => o.label),
          isXfa: true,
          sectionTitle: field.sectionTitle,
        };
      });
  }
  return groupLogicalFormFields(inspection.formFields);
}

export function summarizeFormProgress(
  logicalFields: LogicalFormField[],
  formValues: Record<string, FormFieldValue>,
  dirtyFields: Set<string>,
): PdfFormSummary {
  let fillable = 0;
  let filled = 0;
  let requiredTotal = 0;
  let requiredMissing = 0;

  for (const lf of logicalFields) {
    const val = formValues[lf.name] ?? lf.primaryField.value;
    const empty = isFormValueEmpty(val);
    if (!lf.readOnly) {
      fillable += 1;
    }
    if (!empty) {
      filled += 1;
    }
    if (lf.required) {
      requiredTotal += 1;
      if (empty) {
        requiredMissing += 1;
      }
    }
  }

  return {
    total: logicalFields.length,
    fillable,
    filled,
    requiredTotal,
    requiredMissing,
    dirtyCount: dirtyFields.size,
  };
}

export function buildPdfExportFilename(
  originalName: string | null,
  mode: 'incremental' | 'flattened',
): string {
  const base = originalName?.trim() || 'document.pdf';
  const stripped = base.replace(/\.(filled|flattened)\.pdf$/i, '.pdf');
  const dot = stripped.lastIndexOf('.');
  const stem = dot > 0 ? stripped.slice(0, dot) : stripped;
  return mode === 'flattened' ? `${stem}.flattened.pdf` : `${stem}.filled.pdf`;
}

export function computeCombGeometry(
  boxWidth: number,
  boxHeight: number,
  maxLen: number,
  explicitFontSize?: number | null,
  scale = 1,
): { fontSize: number; cellWidth: number; letterSpacing: number; paddingLeft: number } {
  const safeMax = Math.max(1, maxLen);
  const cellWidth = boxWidth / safeMax;
  const targetFont = explicitFontSize
    ? explicitFontSize * scale
    : Math.min(boxHeight * 0.68, cellWidth * 1.15);
  const fontSize = Math.max(7, Math.min(18, Math.round(targetFont * 10) / 10));
  // Monospace glyph advance is approximately 0.6em
  const charAdvance = fontSize * 0.6;
  const letterSpacing = Math.max(0, cellWidth - charAdvance);
  const paddingLeft = Math.max(0, (cellWidth - charAdvance) * 0.5);
  return { fontSize, cellWidth, letterSpacing, paddingLeft };
}
