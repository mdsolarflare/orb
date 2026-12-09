import { pdfRectToViewport, viewportRectToPdf } from '../adapters/pdf/types';
import type {
  PdfOverlay,
  PdfOverlayColor,
  PdfOverlayFont,
  PdfOverlayKind,
  PdfOverlayTool,
  PdfPageMetrics,
} from '../types';

export interface OverlayDefaultStyle {
  fontSize: number;
  font: PdfOverlayFont;
  bold: boolean;
  color: PdfOverlayColor;
}

export const DEFAULT_OVERLAY_STYLE: OverlayDefaultStyle = {
  fontSize: 12,
  font: 'helvetica',
  bold: false,
  color: 'black',
};

let overlaySeq = 1;

export function makeOverlayId(): string {
  overlaySeq += 1;
  return `ovl-${Date.now().toString(36)}-${overlaySeq}`;
}

export function cloneOverlays(overlays: PdfOverlay[]): PdfOverlay[] {
  return overlays.map((ov) => ({
    ...ov,
    rect: [ov.rect[0], ov.rect[1], ov.rect[2], ov.rect[3]],
  }));
}

export function overlaysEqual(a: PdfOverlay[], b: PdfOverlay[]): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) {
    const x = a[i];
    const y = b[i];
    if (
      x.id !== y.id ||
      x.pageIndex !== y.pageIndex ||
      x.kind !== y.kind ||
      x.text !== y.text ||
      x.font !== y.font ||
      x.bold !== y.bold ||
      x.color !== y.color ||
      Math.abs(x.fontSize - y.fontSize) > 0.01 ||
      Math.abs(x.rect[0] - y.rect[0]) > 0.05 ||
      Math.abs(x.rect[1] - y.rect[1]) > 0.05 ||
      Math.abs(x.rect[2] - y.rect[2]) > 0.05 ||
      Math.abs(x.rect[3] - y.rect[3]) > 0.05
    ) {
      return false;
    }
  }
  return true;
}

export function formatTodayIsoDate(now: Date = new Date()): string {
  const year = now.getFullYear();
  const month = String(now.getMonth() + 1).padStart(2, '0');
  const day = String(now.getDate()).padStart(2, '0');
  return `${year}-${month}-${day}`;
}

export function createOverlayAtViewportPoint(
  tool: Exclude<PdfOverlayTool, 'select'>,
  clickX: number,
  clickY: number,
  page: PdfPageMetrics,
  scale: number,
  style: OverlayDefaultStyle,
): PdfOverlay {
  const pageW = Math.round(page.width * scale);
  const pageH = Math.round(page.height * scale);

  let kind: PdfOverlayKind;
  let initialText = '';
  let boxW: number;
  let boxH: number;
  let left: number;
  let top: number;

  switch (tool) {
    case 'text':
      kind = 'text';
      boxW = Math.min(pageW - 12, Math.round(190 * scale));
      boxH = Math.round(Math.max(24, style.fontSize * 1.9) * scale);
      left = clickX;
      top = clickY - boxH * 0.45;
      break;
    case 'date':
      kind = 'text';
      initialText = formatTodayIsoDate();
      boxW = Math.min(pageW - 12, Math.round(108 * scale));
      boxH = Math.round(Math.max(22, style.fontSize * 1.75) * scale);
      left = clickX;
      top = clickY - boxH * 0.45;
      break;
    case 'whiteout':
      kind = 'whiteout';
      boxW = Math.min(pageW - 12, Math.round(148 * scale));
      boxH = Math.round(22 * scale);
      left = clickX - boxW * 0.5;
      top = clickY - boxH * 0.5;
      break;
    case 'checkmark':
    case 'cross':
    case 'dot': {
      kind = tool;
      const side = Math.round(Math.max(14, style.fontSize * 1.3) * scale);
      boxW = side;
      boxH = side;
      left = clickX - boxW * 0.5;
      top = clickY - boxH * 0.5;
      break;
    }
  }

  const clampedLeft = Math.max(2, Math.min(Math.max(2, pageW - boxW - 2), left));
  const clampedTop = Math.max(2, Math.min(Math.max(2, pageH - boxH - 2), top));
  const rect = viewportRectToPdf(
    { left: clampedLeft, top: clampedTop, width: boxW, height: boxH },
    page,
    scale,
  );

  return {
    id: makeOverlayId(),
    pageIndex: page.pageIndex,
    kind,
    rect,
    text: initialText,
    fontSize: style.fontSize,
    font: style.font,
    bold: style.bold,
    color: style.color,
  };
}

export function nudgeOverlayRect(
  overlay: PdfOverlay,
  dxPt: number,
  dyPt: number,
  page: PdfPageMetrics,
): [number, number, number, number] {
  const vp = pdfRectToViewport(overlay.rect, page, 1);
  const nextLeft = Math.max(0, Math.min(Math.max(0, page.width - vp.width), vp.left + dxPt));
  const nextTop = Math.max(0, Math.min(Math.max(0, page.height - vp.height), vp.top + dyPt));
  return viewportRectToPdf(
    { left: nextLeft, top: nextTop, width: vp.width, height: vp.height },
    page,
    1,
  );
}

export function scaleMarkOverlayRect(
  overlay: PdfOverlay,
  nextFontSize: number,
  page: PdfPageMetrics,
): [number, number, number, number] {
  const vp = pdfRectToViewport(overlay.rect, page, 1);
  const cx = vp.left + vp.width * 0.5;
  const cy = vp.top + vp.height * 0.5;
  const side = Math.max(12, Math.min(Math.min(page.width, page.height), nextFontSize * 1.3));
  const left = Math.max(0, Math.min(Math.max(0, page.width - side), cx - side * 0.5));
  const top = Math.max(0, Math.min(Math.max(0, page.height - side), cy - side * 0.5));
  return viewportRectToPdf({ left, top, width: side, height: side }, page, 1);
}

export function overlayKindLabel(kind: PdfOverlayKind): string {
  switch (kind) {
    case 'text':
      return 'Text';
    case 'checkmark':
      return 'Checkmark';
    case 'cross':
      return 'Cross';
    case 'dot':
      return 'Dot';
    case 'whiteout':
      return 'Whiteout';
  }
}

export function overlaySummaryText(ov: PdfOverlay): string {
  if (ov.kind === 'text') {
    const trimmed = ov.text.trim();
    return trimmed.length > 0 ? trimmed : '(Empty text)';
  }
  return overlayKindLabel(ov.kind);
}

export function overlayZRank(kind: PdfOverlayKind): number {
  return kind === 'whiteout' ? 0 : 1;
}
