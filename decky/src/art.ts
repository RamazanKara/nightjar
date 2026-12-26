/** Covers from the backend, and Steam's pictures made from them. */

import { getCover } from "./backend";
import type { Artwork } from "./steam";

const covers = new Map<string, Promise<string | null>>();

/** Share only pending reads. The tiles keep the data URLs for as long as they need them. */
export function cover(path: string): Promise<string | null> {
  let known = covers.get(path);
  if (!known) {
    known = getCover(path).then(
      (answer) => (answer.ok ? answer.url : null),
      () => null,
    ).finally(() => covers.delete(path));
    covers.set(path, known);
  }
  return known;
}

function load(url: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const image = new Image();
    image.onload = () => resolve(image);
    image.onerror = () => reject(new Error("The cover could not be read."));
    image.src = url;
  });
}

/** `image` over a whole canvas, or all of it in the middle. */
function draw(context: CanvasRenderingContext2D, image: HTMLImageElement, whole: boolean): void {
  const { width, height } = context.canvas;
  const across = width / image.naturalWidth;
  const down = height / image.naturalHeight;
  const scale = whole ? Math.min(across, down) : Math.max(across, down);
  const [w, h] = [image.naturalWidth * scale, image.naturalHeight * scale];
  context.drawImage(image, (width - w) / 2, (height - h) / 2, w, h);
}

function picture(image: HTMLImageElement, width: number, height: number, wide: boolean): string {
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const context = canvas.getContext("2d");
  if (!context) {
    throw new Error("No canvas.");
  }
  if (wide) {
    // The PC sends an upright cover: it stands in front of itself, out of focus.
    context.filter = "blur(24px) brightness(0.55)";
    draw(context, image, false);
    context.filter = "none";
  }
  draw(context, image, wide);
  return canvas.toDataURL("image/png");
}

/** The pictures of a library entry, in the sizes Steam uses. Empty without a cover. */
export async function artwork(path: string | null): Promise<Artwork> {
  const url = path && (await cover(path));
  if (!url) {
    return {};
  }
  const image = await load(url);
  return {
    portrait: picture(image, 600, 900, false),
    wide: picture(image, 920, 430, true),
    hero: picture(image, 1920, 620, true),
  };
}
