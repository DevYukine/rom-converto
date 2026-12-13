import type { Image } from "~/types";

export function imageToDataUrl(img: Image): string {
  return `data:image/png;base64,${img.png_base64}`;
}
