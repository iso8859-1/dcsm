// The DCS install's font and icons for drawings: not part of this editor,
// so without DCS another font is used and icons are shown as a square.
import { useEffect, useState } from "react";
import * as api from "./api";
import { parseColor } from "./drawings";

/// The DCS folder, where the registry does not have it.
export const DCS_FOLDER = "dcsm.dcsFolder";
const dcs = () => localStorage.getItem(DCS_FOLDER);

const FALLBACK = "'DejaVu Sans Condensed', 'Segoe UI', system-ui, sans-serif";
let font: Promise<string> | null = null;

/// The font family of drawing texts, once loaded.
export function useDrawingFont(): string {
  const [family, setFamily] = useState(FALLBACK);
  useEffect(() => {
    font ??= api
      .drawingFile("font", "", dcs())
      .then(async (bytes) => {
        const face = new FontFace("DCS map", bytes);
        document.fonts.add(await face.load());
        return `'DCS map', ${FALLBACK}`;
      })
      .catch(() => FALLBACK);
    font.then(setFamily);
  }, []);
  return family;
}

const images = new Map<string, Promise<ImageBitmap | null>>();
const image = (file: string) => {
  let i = images.get(file);
  if (!i) {
    i = api
      .drawingFile("icon", file, dcs())
      .then((bytes) => createImageBitmap(new Blob([bytes], { type: "image/png" })))
      .catch(() => null);
    images.set(file, i);
  }
  return i;
};

const tinted = new Map<string, string>();
/// An icon in a colour (DCS multiplies them), as a data URL.
async function tint(file: string, color: string): Promise<string> {
  const key = `${file}|${color}`;
  const known = tinted.get(key);
  if (known) return known;
  const img = await image(file);
  const canvas = document.createElement("canvas");
  canvas.width = img?.width ?? 32;
  canvas.height = img?.height ?? 32;
  const ctx = canvas.getContext("2d")!;
  const [r, g, b, a] = parseColor(color);
  if (img) {
    ctx.globalAlpha = a / 255;
    ctx.drawImage(img, 0, 0);
    const d = ctx.getImageData(0, 0, canvas.width, canvas.height);
    for (let i = 0; i < d.data.length; i += 4) {
      d.data[i] *= r / 255;
      d.data[i + 1] *= g / 255;
      d.data[i + 2] *= b / 255;
    }
    ctx.putImageData(d, 0, 0);
  } else {
    ctx.strokeStyle = `rgba(${r},${g},${b},${a / 255})`;
    ctx.lineWidth = 3;
    ctx.strokeRect(4, 4, 24, 24);
  }
  const url = canvas.toDataURL();
  tinted.set(key, url);
  return url;
}

/// Images of these icons (file and colour), as they get loaded.
export function useIcons(wanted: { file: string; color: string }[]): Record<string, string> {
  const [urls, setUrls] = useState<Record<string, string>>({});
  const keys = [...new Set(wanted.map((w) => `${w.file}|${w.color}`))].sort().join("\n");
  useEffect(() => {
    let live = true;
    const list = keys ? keys.split("\n") : [];
    Promise.all(list.map(async (k) => [k, await tint(...(k.split("|") as [string, string]))] as const)).then(
      (all) => live && setUrls(Object.fromEntries(all)),
    );
    return () => {
      live = false;
    };
  }, [keys]);
  return urls;
}
export const listIcons = () => api.drawingIcons(dcs());
