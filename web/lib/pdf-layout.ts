// Sizes and positions of the reader's PDF viewer (zero dependencies).

const MIN_WIDTH = 280;
/** Zoom stops at three times the widest sheet that fits the window. */
const MAX_ZOOM = 3;
/** Browsers refuse or blank larger canvases (iOS Safari stops at 16.7 million pixels). */
const MAX_CANVAS_PIXELS = 16_000_000;

/** A sheet width within bounds; a window narrower than the minimum gets sheets of its own width. */
export function clampPdfWidth(width: number, room: number): number {
  return Math.round(Math.min(Math.max(width, Math.min(MIN_WIDTH, room)), room * MAX_ZOOM));
}

/** The page being read: the last one whose top is above `middle` (`tops` in page order). */
export function currentPdfPage(tops: number[], middle: number): number {
  return Math.max(1, tops.findLastIndex((t) => t <= middle) + 1);
}

/** Canvas pixels per CSS pixel: sharp on dense screens, without passing what a canvas can hold. */
export function pdfOutputScale(width: number, height: number, devicePixelRatio: number): number {
  return Math.min(devicePixelRatio, Math.sqrt(MAX_CANVAS_PIXELS / (width * height)));
}
