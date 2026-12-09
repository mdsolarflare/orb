import { describe, expect, it } from 'vitest';
import { pdfRectToViewport } from '../src/adapters/pdf/types';
import type { PdfPageMetrics } from '../src/types';

const letterPage: PdfPageMetrics = {
  pageIndex: 0,
  width: 612,
  height: 792,
  mediaBox: [0, 0, 612, 792],
  cropBox: [0, 0, 612, 792],
  rotation: 0,
};

describe('pdfRectToViewport', () => {
  it('converts standard bottom-left PDF user space into top-left CSS pixels', () => {
    const vp = pdfRectToViewport([180, 588, 520, 612], letterPage, 1.5);
    expect(vp.left).toBeCloseTo(270);
    expect(vp.top).toBeCloseTo((792 - 612) * 1.5);
    expect(vp.width).toBeCloseTo(340 * 1.5);
    expect(vp.height).toBeCloseTo(24 * 1.5);
  });

  it('respects non-zero cropBox offsets and 90-degree page rotation', () => {
    const rotated: PdfPageMetrics = {
      ...letterPage,
      cropBox: [10, 20, 610, 720],
      width: 700,
      height: 600,
      rotation: 90,
    };
    const vp = pdfRectToViewport([110, 120, 210, 160], rotated, 1);
    expect(vp.left).toBe(100);
    expect(vp.top).toBe(100);
    expect(vp.width).toBe(40);
    expect(vp.height).toBe(100);
  });

  it('handles 180-degree, 270-degree rotations and reversed rect endpoints', () => {
    const rot180: PdfPageMetrics = {
      ...letterPage,
      rotation: 180,
    };
    const vp180 = pdfRectToViewport([520, 612, 180, 588], rot180, 1);
    expect(vp180.left).toBeCloseTo(612 - 520);
    expect(vp180.top).toBeCloseTo(588);
    expect(vp180.width).toBeCloseTo(340);
    expect(vp180.height).toBeCloseTo(24);

    const rot270: PdfPageMetrics = {
      ...letterPage,
      width: 792,
      height: 612,
      rotation: 270,
    };
    const vp270 = pdfRectToViewport([100, 200, 140, 280], rot270, 1);
    expect(vp270.left).toBeCloseTo(792 - 280);
    expect(vp270.top).toBeCloseTo(612 - 140);
    expect(vp270.width).toBeCloseTo(80);
    expect(vp270.height).toBeCloseTo(40);
  });
});
