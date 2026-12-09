import React from 'react';
import type {
  PdfOverlay,
  PdfOverlayColor,
  PdfOverlayFont,
  PdfOverlayTool,
} from '../types';
import type { OverlayDefaultStyle } from '../utils/pdfOverlays';

interface PdfOverlayBarProps {
  activeTool: PdfOverlayTool;
  onToolChange: (tool: PdfOverlayTool) => void;
  defaultStyle: OverlayDefaultStyle;
  onDefaultStyleChange: (patch: Partial<OverlayDefaultStyle>) => void;
  selectedOverlay: PdfOverlay | null;
  onUpdateSelected: (patch: Partial<PdfOverlay>) => void;
  onDuplicateSelected: () => void;
  onDeleteSelected: () => void;
  overlayCount: number;
}

const TOOL_ITEMS: {
  id: PdfOverlayTool;
  label: string;
  glyph: React.ReactNode;
  title: string;
}[] = [
  { id: 'select', label: 'Select', glyph: '↖', title: 'Select, move, or resize overlays (Esc)' },
  { id: 'text', label: 'Text', glyph: 'T', title: 'Click anywhere on a page to place editable text' },
  {
    id: 'date',
    label: 'Date',
    glyph: (
      <svg
        width="12"
        height="12"
        viewBox="0 0 16 16"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.6"
        strokeLinecap="round"
        strokeLinejoin="round"
      >
        <rect x="2" y="3.5" width="12" height="10.5" rx="1.5" />
        <line x1="2" y1="7" x2="14" y2="7" />
        <line x1="5.5" y1="2" x2="5.5" y2="4.5" />
        <line x1="10.5" y1="2" x2="10.5" y2="4.5" />
      </svg>
    ),
    title: 'Click anywhere on a page to stamp today’s date',
  },
  { id: 'checkmark', label: 'Check', glyph: '✓', title: 'Click to place a checkmark' },
  { id: 'cross', label: 'Cross', glyph: '✕', title: 'Click to place an X mark' },
  { id: 'dot', label: 'Dot', glyph: '●', title: 'Click to place a filled radio dot' },
  { id: 'whiteout', label: 'Whiteout', glyph: '▭', title: 'Click to place an opaque whiteout mask' },
];

const COLOR_OPTIONS: { id: PdfOverlayColor; label: string }[] = [
  { id: 'black', label: 'Black ink' },
  { id: 'blue', label: 'Blue ink' },
  { id: 'red', label: 'Red ink' },
];

export const PdfOverlayBar: React.FC<PdfOverlayBarProps> = ({
  activeTool,
  onToolChange,
  defaultStyle,
  onDefaultStyleChange,
  selectedOverlay,
  onUpdateSelected,
  onDuplicateSelected,
  onDeleteSelected,
  overlayCount,
}) => {
  const effectiveFont: PdfOverlayFont = selectedOverlay?.font ?? defaultStyle.font;
  const effectiveBold: boolean = selectedOverlay?.bold ?? defaultStyle.bold;
  const effectiveSize: number = Math.round(selectedOverlay?.fontSize ?? defaultStyle.fontSize);
  const effectiveColor: PdfOverlayColor = selectedOverlay?.color ?? defaultStyle.color;

  const showTextStyle =
    selectedOverlay?.kind === 'text' ||
    (!selectedOverlay && (activeTool === 'text' || activeTool === 'date'));
  const showInkStyle =
    selectedOverlay ? selectedOverlay.kind !== 'whiteout' : activeTool !== 'whiteout';

  const applyStyle = (patch: Partial<OverlayDefaultStyle>) => {
    onDefaultStyleChange(patch);
    if (selectedOverlay) {
      onUpdateSelected(patch);
    }
  };

  const stepSize = (delta: number) => {
    const next = Math.max(8, Math.min(48, effectiveSize + delta));
    applyStyle({ fontSize: next });
  };

  return (
    <div className="orb-overlay-bar" role="toolbar" aria-label="PDF Fill and Overlay tools">
      <div className="orb-overlay-group" role="group" aria-label="Placement tools">
        {TOOL_ITEMS.map((item) => (
          <button
            key={item.id}
            id={`orb-overlay-tool-${item.id}`}
            type="button"
            className={`orb-overlay-tool-btn ${activeTool === item.id ? 'is-active' : ''}`}
            aria-pressed={activeTool === item.id}
            title={item.title}
            onClick={() => onToolChange(item.id)}
          >
            <span className="orb-overlay-tool-glyph" aria-hidden="true">
              {item.glyph}
            </span>
            <span>{item.label}</span>
          </button>
        ))}
      </div>

      {showInkStyle && (
        <>
          <span className="orb-overlay-sep" aria-hidden="true" />
          <div className="orb-overlay-group" role="group" aria-label="Overlay styling">
            {showTextStyle && (
              <>
                <select
                  id="orb-overlay-font-select"
                  className="orb-overlay-select"
                  aria-label="Overlay font family"
                  value={effectiveFont}
                  onChange={(e) => applyStyle({ font: e.target.value as PdfOverlayFont })}
                >
                  <option value="helvetica">Sans</option>
                  <option value="times">Serif</option>
                  <option value="courier">Mono</option>
                </select>
                <button
                  id="orb-overlay-bold-btn"
                  type="button"
                  className={`orb-overlay-mini-btn ${effectiveBold ? 'is-active' : ''}`}
                  aria-pressed={effectiveBold}
                  title="Bold text"
                  onClick={() => applyStyle({ bold: !effectiveBold })}
                >
                  <strong>B</strong>
                </button>
              </>
            )}

            <div className="orb-overlay-size-stepper" aria-label="Overlay size">
              <button
                id="orb-overlay-size-dec"
                type="button"
                className="orb-overlay-mini-btn"
                title="Decrease size"
                aria-label="Decrease overlay size"
                onClick={() => stepSize(-1)}
              >
                −
              </button>
              <span className="orb-overlay-size-val">{effectiveSize}pt</span>
              <button
                id="orb-overlay-size-inc"
                type="button"
                className="orb-overlay-mini-btn"
                title="Increase size"
                aria-label="Increase overlay size"
                onClick={() => stepSize(1)}
              >
                +
              </button>
            </div>

            <div className="orb-overlay-colors" role="group" aria-label="Ink color">
              {COLOR_OPTIONS.map((c) => (
                <button
                  key={c.id}
                  id={`orb-overlay-color-${c.id}`}
                  type="button"
                  className={`orb-overlay-color-btn color-${c.id} ${effectiveColor === c.id ? 'is-active' : ''}`}
                  aria-label={c.label}
                  aria-pressed={effectiveColor === c.id}
                  title={c.label}
                  onClick={() => applyStyle({ color: c.id })}
                >
                  <span className="orb-overlay-swatch" />
                </button>
              ))}
            </div>
          </div>
        </>
      )}

      {selectedOverlay && (
        <>
          <span className="orb-overlay-sep" aria-hidden="true" />
          <div className="orb-overlay-group" role="group" aria-label="Selected overlay actions">
            <button
              id="orb-overlay-duplicate-btn"
              type="button"
              className="orb-overlay-mini-btn"
              title="Duplicate selected overlay"
              onClick={onDuplicateSelected}
            >
              Duplicate
            </button>
            <button
              id="orb-overlay-delete-btn"
              type="button"
              className="orb-overlay-mini-btn danger"
              title="Delete selected overlay (Delete)"
              onClick={onDeleteSelected}
            >
              Delete
            </button>
          </div>
        </>
      )}

      <div className="orb-overlay-hint">
        {activeTool !== 'select' ? (
          <span>
            Click on any page to place <strong>{activeTool}</strong> · Esc to finish
          </span>
        ) : selectedOverlay ? (
          <span>Drag to move · Corner handle to resize · Arrow keys to nudge</span>
        ) : overlayCount > 0 ? (
          <span>
            {overlayCount} overlay{overlayCount === 1 ? '' : 's'} placed
          </span>
        ) : (
          <span>Fill &amp; Overlay</span>
        )}
      </div>
    </div>
  );
};
