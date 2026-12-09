import { describe, expect, it } from 'vitest';
import { pdfRectToViewport, viewportRectToPdf } from '../src/adapters/pdf/types';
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

describe('viewportRectToPdf', () => {
  it('inverts pdfRectToViewport across 0, 90, 180, 270 rotations, cropBox offsets, and scale', () => {
    const cases: { page: PdfPageMetrics; rect: [number, number, number, number]; scale: number }[] =
      [
        {
          page: letterPage,
          rect: [72, 640, 280, 668],
          scale: 1.15,
        },
        {
          page: {
            ...letterPage,
            cropBox: [12, 24, 600, 760],
            width: 588,
            height: 736,
            rotation: 0,
          },
          rect: [80, 120, 240, 170],
          scale: 1.5,
        },
        {
          page: {
            ...letterPage,
            cropBox: [10, 20, 610, 720],
            width: 700,
            height: 600,
            rotation: 90,
          },
          rect: [110, 120, 210, 160],
          scale: 1.25,
        },
        {
          page: {
            ...letterPage,
            cropBox: [15, 25, 605, 785],
            width: 590,
            height: 760,
            rotation: 180,
          },
          rect: [120, 300, 320, 340],
          scale: 1.15,
        },
        {
          page: {
            ...letterPage,
            cropBox: [10, 30, 610, 750],
            width: 720,
            height: 600,
            rotation: 270,
          },
          rect: [100, 200, 160, 290],
          scale: 1.4,
        },
      ];

    for (const { page, rect, scale } of cases) {
      const vp = pdfRectToViewport(rect, page, scale);
      const back = viewportRectToPdf(vp, page, scale);
      expect(back[0]).toBeCloseTo(rect[0], 5);
      expect(back[1]).toBeCloseTo(rect[1], 5);
      expect(back[2]).toBeCloseTo(rect[2], 5);
      expect(back[3]).toBeCloseTo(rect[3], 5);
    }
  });
});

