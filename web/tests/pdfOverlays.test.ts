import { describe, expect, it } from 'vitest';
import { pdfRectToViewport } from '../src/adapters/pdf/types';
import type { PdfPageMetrics } from '../src/types';
import {
  cloneOverlays,
  createOverlayAtViewportPoint,
  DEFAULT_OVERLAY_STYLE,
  formatTodayIsoDate,
  nudgeOverlayRect,
  overlaysEqual,
  overlaySummaryText,
  overlayZRank,
  scaleMarkOverlayRect,
} from '../src/utils/pdfOverlays';

const letterPage: PdfPageMetrics = {
  pageIndex: 0,
  width: 612,
  height: 792,
  mediaBox: [0, 0, 612, 792],
  cropBox: [0, 0, 612, 792],
  rotation: 0,
};

describe('pdfOverlays utilities', () => {
  it('places text, date, mark, and whiteout overlays clamped within page bounds', () => {
    const scale = 1.25;
    const textOv = createOverlayAtViewportPoint(
      'text',
      740, // near right edge of 612 * 1.25 = 765
      10, // near top edge
      letterPage,
      scale,
      DEFAULT_OVERLAY_STYLE,
    );
    expect(textOv.kind).toBe('text');
    expect(textOv.text).toBe('');
    expect(textOv.pageIndex).toBe(0);
    const textVp = pdfRectToViewport(textOv.rect, letterPage, scale);
    expect(textVp.left).toBeGreaterThanOrEqual(1);
    expect(textVp.left + textVp.width).toBeLessThanOrEqual(Math.round(letterPage.width * scale));
    expect(textVp.top).toBeGreaterThanOrEqual(1);

    const dateOv = createOverlayAtViewportPoint(
      'date',
      200,
      300,
      letterPage,
      1,
      { ...DEFAULT_OVERLAY_STYLE, color: 'blue', bold: true },
    );
    expect(dateOv.kind).toBe('text');
    expect(dateOv.text).toMatch(/^\d{4}-\d{2}-\d{2}$/);
    expect(dateOv.color).toBe('blue');
    expect(dateOv.bold).toBe(true);

    const checkOv = createOverlayAtViewportPoint(
      'checkmark',
      100,
      200,
      letterPage,
      1,
      DEFAULT_OVERLAY_STYLE,
    );
    expect(checkOv.kind).toBe('checkmark');
    const checkVp = pdfRectToViewport(checkOv.rect, letterPage, 1);
    expect(checkVp.width).toBeCloseTo(checkVp.height, 2);

    const whiteoutOv = createOverlayAtViewportPoint(
      'whiteout',
      300,
      400,
      letterPage,
      1,
      DEFAULT_OVERLAY_STYLE,
    );
    expect(whiteoutOv.kind).toBe('whiteout');
    expect(overlayZRank(whiteoutOv.kind)).toBeLessThan(overlayZRank(textOv.kind));
    expect(overlayZRank(whiteoutOv.kind)).toBeLessThan(overlayZRank(checkOv.kind));
  });

  it('nudges overlays cleanly in viewport directions even on rotated pages and clamps edges', () => {
    const rot90: PdfPageMetrics = {
      pageIndex: 1,
      width: 792,
      height: 612,
      mediaBox: [0, 0, 612, 792],
      cropBox: [0, 0, 612, 792],
      rotation: 90,
    };
    const placed = createOverlayAtViewportPoint(
      'cross',
      120,
      140,
      rot90,
      1,
      DEFAULT_OVERLAY_STYLE,
    );
    const before = pdfRectToViewport(placed.rect, rot90, 1);
    const nudgedRect = nudgeOverlayRect(placed, 15, -10, rot90);
    const after = pdfRectToViewport(nudgedRect, rot90, 1);
    expect(after.left).toBeCloseTo(before.left + 15, 3);
    expect(after.top).toBeCloseTo(before.top - 10, 3);

    // Extreme nudge clamps cleanly at 0,0
    const clampedRect = nudgeOverlayRect(placed, -5000, -5000, rot90);
    const clampedVp = pdfRectToViewport(clampedRect, rot90, 1);
    expect(clampedVp.left).toBeCloseTo(0, 3);
    expect(clampedVp.top).toBeCloseTo(0, 3);
  });

  it('scales mark overlays around their center when stepping size', () => {
    const mark = createOverlayAtViewportPoint(
      'dot',
      250,
      300,
      letterPage,
      1,
      { ...DEFAULT_OVERLAY_STYLE, fontSize: 12 },
    );
    const before = pdfRectToViewport(mark.rect, letterPage, 1);
    const scaledRect = scaleMarkOverlayRect(mark, 24, letterPage);
    const after = pdfRectToViewport(scaledRect, letterPage, 1);

    expect(after.width).toBeGreaterThan(before.width);
    expect(after.width).toBeCloseTo(after.height, 3);
    expect(after.left + after.width * 0.5).toBeCloseTo(before.left + before.width * 0.5, 3);
    expect(after.top + after.height * 0.5).toBeCloseTo(before.top + before.height * 0.5, 3);
  });

  it('clones, compares equality, formats dates, and summarizes overlays accurately', () => {
    expect(formatTodayIsoDate(new Date(2026, 4, 7))).toBe('2026-05-07');

    const a = [
      createOverlayAtViewportPoint('text', 100, 100, letterPage, 1, DEFAULT_OVERLAY_STYLE),
    ];
    a[0].text = 'Ada Lovelace';
    const b = cloneOverlays(a);
    expect(overlaysEqual(a, b)).toBe(true);

    b[0].rect[0] += 2;
    expect(overlaysEqual(a, b)).toBe(false);

    expect(overlaySummaryText(a[0])).toBe('Ada Lovelace');
    a[0].text = '   ';
    expect(overlaySummaryText(a[0])).toBe('(Empty text)');
  });
});
