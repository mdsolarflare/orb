import { describe, expect, it } from 'vitest';
import type { FormFieldValue, PdfFormField, PdfInspection } from '../src/types';
import {
  buildInitialFormValues,
  buildInitialInspectionFormValues,
  buildPdfExportFilename,
  computeCombGeometry,
  computeDirtyFields,
  formatFormFieldValue,
  formValuesEqual,
  groupInspectionFormFields,
  groupLogicalFormFields,
  isDynamicXfaInspection,
  isFormValueEmpty,
  resolveChoiceOptions,
  summarizeFormProgress,
} from '../src/utils/pdfForms';

function makeField(overrides: Partial<PdfFormField> & { id: string; name: string }): PdfFormField {
  return {
    objectId: [10, 0],
    parentObjectId: null,
    tooltip: null,
    fieldType: 'text',
    pageIndex: 0,
    rect: [0, 0, 100, 20],
    value: { kind: 'text', value: '' },
    defaultValue: { kind: 'text', value: '' },
    options: [],
    choiceOptions: [],
    onState: null,
    optionLabel: null,
    multiline: false,
    password: false,
    comb: false,
    editable: false,
    multiSelect: false,
    mutuallyExclusive: false,
    noToggleToOff: false,
    readOnly: false,
    required: false,
    hidden: false,
    maxLen: null,
    alignment: 'left',
    fontSize: null,
    ...overrides,
  };
}

describe('pdfForms helpers', () => {
  it('compares form values accurately across all kinds including multiChoice order independence', () => {
    expect(formValuesEqual({ kind: 'text', value: 'Ada' }, { kind: 'text', value: 'Ada' })).toBe(
      true,
    );
    expect(formValuesEqual({ kind: 'text', value: 'Ada' }, { kind: 'text', value: 'Grace' })).toBe(
      false,
    );
    expect(formValuesEqual({ kind: 'bool', value: true }, { kind: 'bool', value: true })).toBe(
      true,
    );
    expect(
      formValuesEqual(
        { kind: 'multiChoice', value: ['Alpha', 'Gamma'] },
        { kind: 'multiChoice', value: ['Gamma', 'Alpha'] },
      ),
    ).toBe(true);
    expect(
      formValuesEqual(
        { kind: 'multiChoice', value: ['Alpha'] },
        { kind: 'multiChoice', value: ['Alpha', 'Gamma'] },
      ),
    ).toBe(false);
    expect(formValuesEqual({ kind: 'choice', value: 'NY' }, { kind: 'text', value: 'NY' })).toBe(
      false,
    );
  });

  it('detects empty values across text, bool, choice, Off, and multiChoice', () => {
    expect(isFormValueEmpty({ kind: 'text', value: '   ' })).toBe(true);
    expect(isFormValueEmpty({ kind: 'text', value: 'hello' })).toBe(false);
    expect(isFormValueEmpty({ kind: 'bool', value: false })).toBe(true);
    expect(isFormValueEmpty({ kind: 'bool', value: true })).toBe(false);
    expect(isFormValueEmpty({ kind: 'choice', value: 'Off' })).toBe(true);
    expect(isFormValueEmpty({ kind: 'choice', value: 'off' })).toBe(true);
    expect(isFormValueEmpty({ kind: 'choice', value: '' })).toBe(true);
    expect(isFormValueEmpty({ kind: 'choice', value: 'Standard' })).toBe(false);
    expect(isFormValueEmpty({ kind: 'multiChoice', value: [] })).toBe(true);
    expect(isFormValueEmpty({ kind: 'multiChoice', value: ['A'] })).toBe(false);
    expect(isFormValueEmpty({ kind: 'none' })).toBe(true);
  });

  it('tracks dirty fields and clears dirty status when reverted to original value', () => {
    const fields = [
      makeField({ id: 'f1', name: 'FullName', value: { kind: 'text', value: 'Ada' } }),
      makeField({
        id: 'f2',
        name: 'Agree',
        fieldType: 'checkbox',
        value: { kind: 'bool', value: false },
      }),
    ];
    const initial = buildInitialFormValues(fields);
    const edited: Record<string, FormFieldValue> = {
      ...initial,
      FullName: { kind: 'text', value: 'Grace' },
      Agree: { kind: 'bool', value: true },
    };
    expect(Array.from(computeDirtyFields(initial, edited)).sort()).toEqual(['Agree', 'FullName']);

    // Revert FullName back to initial value
    const partiallyReverted: Record<string, FormFieldValue> = {
      ...edited,
      FullName: { kind: 'text', value: 'Ada' },
    };
    expect(Array.from(computeDirtyFields(initial, partiallyReverted))).toEqual(['Agree']);
  });

  it('groups shared-name radio, checkbox, and mirrored widgets into logical fields and filters hidden/signature widgets', () => {
    const fields: PdfFormField[] = [
      makeField({
        id: 'w1',
        name: 'FullName',
        tooltip: 'Applicant Full Name',
        required: true,
        value: { kind: 'text', value: '' },
      }),
      makeField({
        id: 'w2',
        name: 'FullName',
        pageIndex: 1,
        value: { kind: 'text', value: '' },
      }),
      makeField({
        id: 'w3',
        name: 'Tier',
        fieldType: 'radio',
        onState: 'Standard',
        optionLabel: 'Standard Plan',
        value: { kind: 'choice', value: 'Standard' },
      }),
      makeField({
        id: 'w4',
        name: 'Tier',
        fieldType: 'radio',
        onState: 'Executive',
        optionLabel: 'Executive Plan',
        value: { kind: 'choice', value: 'Standard' },
      }),
      makeField({
        id: 'w5',
        name: 'HiddenCalc',
        hidden: true,
      }),
      makeField({
        id: 'w6',
        name: 'Sig1',
        fieldType: 'signature',
        value: { kind: 'none' },
      }),
    ];

    const logical = groupLogicalFormFields(fields);
    expect(logical).toHaveLength(2);
    expect(logical[0].name).toBe('FullName');
    expect(logical[0].label).toBe('Applicant Full Name');
    expect(logical[0].widgets).toHaveLength(2);
    expect(logical[1].name).toBe('Tier');
    expect(logical[1].widgets).toHaveLength(2);
    expect(logical[1].optionLabels).toEqual(['Standard Plan', 'Executive Plan']);

    const initial = buildInitialFormValues(fields);
    const summary = summarizeFormProgress(logical, initial, new Set(['Tier']));
    expect(summary).toEqual({
      total: 2,
      fillable: 2,
      filled: 1,
      requiredTotal: 1,
      requiredMissing: 1,
      dirtyCount: 1,
    });
  });

  it('resolves choice export/display options, formats labels, and masks password values', () => {
    const stateField = makeField({
      id: 'st',
      name: 'State',
      fieldType: 'dropdown',
      editable: true,
      options: ['California', 'New York'],
      choiceOptions: [
        { exportValue: 'CA', label: 'California' },
        { exportValue: 'NY', label: 'New York' },
      ],
    });

    const opts = resolveChoiceOptions(stateField, 'WA');
    expect(opts[0]).toEqual({ exportValue: 'WA', label: 'WA' });
    expect(opts[1]).toEqual({ exportValue: 'CA', label: 'California' });

    expect(formatFormFieldValue(stateField, { kind: 'choice', value: 'NY' })).toBe('New York');
    expect(
      formatFormFieldValue(stateField, { kind: 'multiChoice', value: ['CA', 'NY'] }),
    ).toBe('California, New York');

    const pwField = makeField({
      id: 'pw',
      name: 'Pin',
      password: true,
    });
    expect(formatFormFieldValue(pwField, { kind: 'text', value: 'secret123' })).toBe('•••••••••');
  });

  it('generates clean export filenames without stacking suffixes', () => {
    expect(buildPdfExportFilename('w9-form.pdf', 'incremental')).toBe('w9-form.filled.pdf');
    expect(buildPdfExportFilename('w9-form.filled.pdf', 'incremental')).toBe('w9-form.filled.pdf');
    expect(buildPdfExportFilename('w9-form.filled.pdf', 'flattened')).toBe('w9-form.flattened.pdf');
    expect(buildPdfExportFilename(null, 'flattened')).toBe('document.flattened.pdf');
  });

  it('computes sensible comb field geometry for monospace character boxes', () => {
    const geom = computeCombGeometry(180, 22, 9, null, 1);
    expect(geom.cellWidth).toBeCloseTo(20);
    expect(geom.fontSize).toBeGreaterThanOrEqual(7);
    expect(geom.fontSize).toBeLessThanOrEqual(18);
    expect(geom.letterSpacing).toBeGreaterThan(0);
    expect(geom.paddingLeft).toBeGreaterThan(0);
  });

  it('handles Dynamic XFA inspection grouping, initial values, radio labels, and progress summary', () => {
    const inspection: PdfInspection = {
      title: 'Travel Form',
      author: null,
      subject: null,
      pdfVersion: '1.7',
      pageCount: 1,
      pages: [
        {
          pageIndex: 0,
          width: 612,
          height: 792,
          mediaBox: [0, 0, 612, 792],
          cropBox: [0, 0, 612, 792],
          rotation: 0,
        },
      ],
      outline: [],
      formFields: [],
      overlays: [],
      xfaForm: {
        kind: 'dynamic',
        title: 'Travel Form',
        xfaVersion: '3.3',
        hasDatasets: true,
        sections: [
          {
            id: 'xfa-sec-1',
            title: 'Employee Info',
            items: [
              { kind: 'fieldRef', fieldId: 'xfa-f-1' },
              { kind: 'fieldRef', fieldId: 'xfa-f-2' },
              { kind: 'fieldRef', fieldId: 'xfa-f-3' },
            ],
          },
        ],
        fields: [
          {
            id: 'xfa-f-1',
            name: 'Form.EmployeeInfo.FullName',
            dataPath: ['Form', 'EmployeeInfo', 'FullName'],
            label: 'Full Name',
            tooltip: 'Legal name',
            sectionId: 'xfa-sec-1',
            sectionTitle: 'Employee Info',
            fieldType: 'text',
            value: { kind: 'text', value: '' },
            readOnly: false,
            required: true,
            multiline: false,
            password: false,
            comb: false,
            maxLen: null,
            editable: false,
            multiSelect: false,
            alignment: 'left',
            inputHint: null,
            onValue: null,
            offValue: null,
            choiceOptions: [],
          },
          {
            id: 'xfa-f-2',
            name: 'Form.EmployeeInfo.Tier',
            dataPath: ['Form', 'EmployeeInfo', 'Tier'],
            label: 'Approval Tier',
            tooltip: null,
            sectionId: 'xfa-sec-1',
            sectionTitle: 'Employee Info',
            fieldType: 'radio',
            value: { kind: 'choice', value: 'INTL' },
            readOnly: false,
            required: true,
            multiline: false,
            password: false,
            comb: false,
            maxLen: null,
            editable: false,
            multiSelect: false,
            alignment: 'left',
            inputHint: null,
            onValue: null,
            offValue: null,
            choiceOptions: [
              { exportValue: 'STD', label: 'Standard Domestic' },
              { exportValue: 'INTL', label: 'International' },
            ],
          },
          {
            id: 'xfa-f-3',
            name: 'Form.EmployeeInfo.Sig',
            dataPath: ['Form', 'EmployeeInfo', 'Sig'],
            label: 'Signature',
            tooltip: null,
            sectionId: 'xfa-sec-1',
            sectionTitle: 'Employee Info',
            fieldType: 'signature',
            value: { kind: 'none' },
            readOnly: true,
            required: false,
            multiline: false,
            password: false,
            comb: false,
            maxLen: null,
            editable: false,
            multiSelect: false,
            alignment: 'left',
            inputHint: 'signature',
            onValue: null,
            offValue: null,
            choiceOptions: [],
          },
        ],
      },
      signatures: [],
      hasSignatures: false,
      hasForms: true,
      diagnostics: [],
    };

    expect(isDynamicXfaInspection(inspection)).toBe(true);
    const initial = buildInitialInspectionFormValues(inspection);
    expect(Object.keys(initial)).toEqual([
      'Form.EmployeeInfo.FullName',
      'Form.EmployeeInfo.Tier',
    ]);
    const grouped = groupInspectionFormFields(inspection);
    expect(grouped).toHaveLength(2);
    expect(grouped[0].isXfa).toBe(true);
    expect(grouped[0].sectionTitle).toBe('Employee Info');
    expect(formatFormFieldValue(grouped[1].primaryField, initial['Form.EmployeeInfo.Tier'])).toBe(
      'International',
    );

    const summary = summarizeFormProgress(grouped, initial, new Set());
    expect(summary).toEqual({
      total: 2,
      fillable: 2,
      filled: 1,
      requiredTotal: 2,
      requiredMissing: 1,
      dirtyCount: 0,
    });
  });
});
