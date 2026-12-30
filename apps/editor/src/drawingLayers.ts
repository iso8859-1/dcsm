// The map layers that show drawings (below units), and the handles of the
// selected one (above everything).
import { useMemo } from "react";
import type { Layer, LayerExtension } from "@deck.gl/core";
import { IconLayer, PathLayer, ScatterplotLayer, SolidPolygonLayer, TextLayer } from "@deck.gl/layers";
import type { Drawing, DrawingAt, DrawingsView } from "./api";
import { useDrawingFont, useIcons } from "./drawingFiles";
import { handles, outline, parseColor, strokes, type Color, type Handle, type Point, type Stroke } from "./drawings";

/// A drawing on the map; a new one being drawn has no place yet.
export interface DrawingItem {
  at: DrawingAt | null;
  o: Drawing;
}
interface Shape extends DrawingItem {
  path: Point[];
}

/// How to draw on the ground of the 3D view.
export interface OnTheGround {
  at: (p: Point) => [number, number, number];
  drape: (path: Point[]) => [number, number, number][];
  /// Changes when these give other heights.
  version: string;
  lines: LayerExtension[];
  marks: LayerExtension[];
}

/// Something to click even where nothing is painted.
const seen = ([r, g, b, a]: Color): Color => [r, g, b, Math.max(a, 1)];

export function useDrawingLayers(props: {
  /// Starts the layers' ids.
  prefix: "draw" | "zone";
  /// No corners are added.
  fixed?: boolean;
  drawings: DrawingsView | null;
  /// A drawing as it looks while dragged.
  changed: { at: DrawingAt; o: Drawing } | null;
  /// The one being drawn: the finished look, or only its corners so far.
  draft: Drawing | null;
  draftPath: Point[];
  selected: DrawingAt | null;
  selectedVertex: number | null;
  /// Drawings can be clicked and edited (the Drawings tab is open).
  active: boolean;
  /// The zoom, in steps.
  zoom: number;
  centre: Point;
  /// The 3D view: patterns become plain lines there, and areas outlines.
  ground: OnTheGround | null;
}): { below: Layer[]; above: Layer[]; selected: Drawing | null } {
  const { drawings, changed, draft, selected, active, ground, prefix, fixed } = props;
  const at = ground?.at ?? ((p: Point) => p);
  const drape = ground?.drape ?? ((p: Point[]) => p);
  const version = ground?.version;
  const line = { billboard: !!ground, extensions: ground?.lines ?? [] };
  const mark = { extensions: ground?.marks ?? [] };
  const family = useDrawingFont();
  const same = (a: DrawingAt | null, b: DrawingAt | null) => !!a && !!b && a.layer === b.layer && a.index === b.index;
  const items = useMemo(() => {
    const out: DrawingItem[] = [];
    for (const l of drawings?.layers ?? []) {
      if (!l.visible) continue;
      l.objects.forEach((o, index) => {
        if (o.visible === false) return;
        const at = { layer: l.name, index, name: o.name };
        out.push({ at, o: changed && same(changed.at, at) ? changed.o : o });
      });
    }
    if (draft) out.push({ at: null, o: draft });
    return out;
  }, [drawings, changed, draft]);
  const shapes = useMemo<Shape[]>(
    () =>
      items
        .filter(({ o }) => o.primitiveType === "Line" || o.primitiveType === "Polygon")
        .map((i) => ({ ...i, path: outline(i.o) }))
        .filter((s) => s.path.length > 1),
    [items],
  );
  const fills = useMemo(
    () => shapes.filter((s) => s.o.primitiveType === "Polygon" && parseColor(s.o.fillColorString)[3] > 0),
    [shapes],
  );
  const solid = useMemo(() => shapes.filter((s) => (!!ground || s.o.style === "solid") && (s.o.thickness ?? 1) > 0), [shapes, !ground]);
  const texts = useMemo(() => items.filter((i) => i.o.primitiveType === "TextBox" && i.o.text), [items]);
  const icons = useMemo(() => items.filter((i) => i.o.primitiveType === "Icon"), [items]);
  const urls = useIcons(icons.map(({ o }) => ({ file: o.file ?? "", color: o.colorString })));

  // Patterns only around the view, made again when it leaves that area.
  const mpp = 1 / 2 ** props.zoom;
  const [vw, vh] = [(window.innerWidth / 2) * mpp, (window.innerHeight / 2) * mpp];
  const [qx, qy] = [Math.round(props.centre[0] / vw) * vw, Math.round(props.centre[1] / vh) * vh];
  const patterned = useMemo(() => {
    const out: Stroke[] = [];
    const box = [qx - 2 * vw, qy - 2 * vh, qx + 2 * vw, qy + 2 * vh];
    if (!ground) for (const s of shapes) if (s.o.style !== "solid") strokes(s.path, s.o, mpp, box, out);
    return out;
  }, [shapes, mpp, qx, qy, vw, vh, !ground]);

  const selectedItem = items.find((i) => same(i.at, selected))?.o ?? null;
  const grips = useMemo(() => (active && selectedItem ? handles(selectedItem, mpp).filter((h) => !fixed || h.kind !== "insert") : []), [active, selectedItem, mpp, fixed]);

  const below: Layer[] = [
    new SolidPolygonLayer<Shape>({
      id: `${prefix}-fills`,
      data: ground ? [] : fills,
      getPolygon: (d) => d.path,
      getFillColor: (d) => parseColor(d.o.fillColorString),
      pickable: active,
    }),
    new PathLayer<Shape>({
      id: `${prefix}-lines`,
      data: solid,
      ...line,
      getPath: (d) => drape(d.path),
      updateTriggers: { getPath: version },
      getColor: (d) => parseColor(d.o.colorString),
      getWidth: (d) => d.o.thickness ?? 1,
      widthUnits: "pixels",
      jointRounded: true,
    }),
    new PathLayer<Stroke>({
      id: `${prefix}-patterns`,
      data: patterned,
      getPath: (d) => d.path,
      getColor: (d) => d.color,
      getWidth: (d) => d.width,
      widthUnits: "common",
    }),
    // Unseen and wider, to click thin lines.
    new PathLayer<Shape>({
      id: `${prefix}-hits`,
      data: active ? shapes : [],
      ...line,
      getPath: (d) => drape(d.path),
      updateTriggers: { getPath: version },
      getColor: [0, 0, 0, 1],
      getWidth: (d) => Math.max(10, d.o.thickness ?? 0),
      widthUnits: "pixels",
      pickable: true,
    }),
    new IconLayer<DrawingItem>({
      id: `${prefix}-icons`,
      data: icons.filter(({ o }) => urls[`${o.file}|${o.colorString}`]),
      ...mark,
      getPosition: ({ o }) => at([o.mapY, o.mapX]),
      updateTriggers: { getPosition: version },
      getIcon: ({ o }) => ({ url: urls[`${o.file}|${o.colorString}`], width: 32, height: 32 }),
      getSize: ({ o }) => 32 * (o.scale ?? 1),
      getAngle: ({ o }) => -(o.angle ?? 0),
      pickable: active,
    }),
    new TextLayer<DrawingItem>({
      id: `${prefix}-texts`,
      data: texts,
      ...mark,
      getPosition: ({ o }) => at([o.mapY, o.mapX]),
      getText: ({ o }) => o.text ?? "",
      getSize: ({ o }) => o.fontSize ?? 24,
      getColor: ({ o }) => parseColor(o.colorString),
      getAngle: ({ o }) => -(o.angle ?? 0),
      // The position is the top left corner.
      getTextAnchor: "start",
      getAlignmentBaseline: "top",
      background: true,
      getBackgroundColor: ({ o }) => seen(parseColor(o.fillColorString)),
      getBorderColor: ({ at, o }) =>
        active && same(at, selected) ? [255, 220, 0, 255] : o.borderThickness ? parseColor(o.colorString) : [0, 0, 0, 0],
      getBorderWidth: ({ at, o }) => Math.max(o.borderThickness ?? 0, active && same(at, selected) ? 2 : 0),
      backgroundPadding: [3, 1],
      lineHeight: 1.17,
      fontFamily: family,
      characterSet: "auto",
      pickable: active,
      updateTriggers: { getPosition: version, getBorderColor: [selected, active], getBorderWidth: [selected, active] },
    }),
  ];
  const above: Layer[] = [
    // The corners so far, while there is no shape yet.
    new PathLayer<Point[]>({
      id: `${prefix}-draft`,
      data: props.draftPath.length > 1 ? [props.draftPath] : [],
      ...line,
      getPath: (d) => drape(d),
      updateTriggers: { getPath: version },
      getColor: [255, 220, 0],
      getWidth: 1.5,
      widthUnits: "pixels",
    }),
    new ScatterplotLayer<Handle>({
      id: `${prefix}-handles`,
      data: grips,
      ...mark,
      billboard: !!ground,
      getPosition: (h) => at(h.position),
      getRadius: (h) => (h.kind === "insert" ? 3.5 : 5.5),
      radiusUnits: "pixels",
      getFillColor: (h) =>
        h.kind === "rotate"
          ? [70, 175, 95]
          : h.kind === "vertex" && h.index === props.selectedVertex
            ? [255, 220, 0]
            : [255, 255, 255, h.kind === "insert" ? 180 : 255],
      getLineColor: [30, 30, 35],
      getLineWidth: 1.5,
      lineWidthUnits: "pixels",
      stroked: true,
      pickable: true,
      updateTriggers: { getPosition: version, getFillColor: props.selectedVertex },
    }),
  ];
  return { below, above, selected: selectedItem };
}
