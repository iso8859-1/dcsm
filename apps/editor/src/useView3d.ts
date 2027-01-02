// The 3D view of the map: camera, input, and the layers of the ground.
import { useCallback, useEffect, useMemo, useRef, useState, type RefObject } from "react";
import type { Layer, OrbitView } from "@deck.gl/core";
import * as api from "./api";
import { DCS_FOLDER } from "./drawingFiles";
import {
  FAR,
  add,
  atGround,
  atLevel,
  cameraAt,
  direction,
  distanceOf,
  eyeOf,
  isCamera,
  pixelOf,
  rayAt,
  retarget,
  viewFor,
  zoomAbout,
  type Camera,
  type Vec3,
} from "./camera3d";
import { Ground3d, type Look } from "./ground3d";
import { GroundLayer, type GroundStyle } from "./groundLayer";
import type { ViewState } from "./MapView";
import { thingsLayers } from "./things3d";

/// Remembered settings of the 3D view.
export interface Settings3d {
  exaggeration: number;
  forestOpacity: number;
  fences: boolean;
  masts: boolean;
  small: boolean;
  /// The ground as in the map's satellite image.
  satellite: boolean;
  /// Eye height for standing on the ground, metres.
  eye: number;
}
const DEFAULTS: Settings3d = {
  exaggeration: 1,
  forestOpacity: 1,
  fences: true,
  masts: true,
  small: false,
  satellite: false,
  eye: 2,
};
const KEY = "dcsm.3d";

export function useSettings3d() {
  const [s, set] = useState<Settings3d>(() => {
    try {
      return { ...DEFAULTS, ...JSON.parse(localStorage.getItem(KEY) ?? "{}") };
    } catch {
      return DEFAULTS;
    }
  });
  const change = useCallback((p: Partial<Settings3d>) => {
    set((old) => {
      const next = { ...old, ...p };
      localStorage.setItem(KEY, JSON.stringify(next));
      return next;
    });
  }, []);
  return [s, change] as const;
}

/// DCS gives no height for its forest areas: that of usual trees.
export const FOREST_HEIGHT = 15;
/// Below this height above the ground the camera turns on the spot, as if
/// standing there; higher up it turns about the ground it looks at.
const STANDING = 40;

export interface View3d {
  on: boolean;
  view: OrbitView | null;
  /// Under everything, and the forests (see-through) over the objects.
  below: Layer[];
  forests: Layer[];
  /// The height to draw at, exaggerated.
  ground: (east: number, north: number) => number;
  /// Changes when `ground` gives other heights.
  version: string;
  /// The map position at a pixel: on the ground, or on a level (exaggerated).
  at: (x: number, y: number, level?: number | null) => [number, number] | null;
  /// Whether the ground hides a point (exaggerated height).
  hidden: (p: Vec3, x: number, y: number) => boolean;
  /// Those of `labels` in view that do not cover each other, nearest first.
  visibleLabels: <L extends { text: string; dy: number }>(labels: L[], place: (l: L) => Vec3) => L[];
  busy: boolean;
  problem: string | null;
  /// The map has a satellite image to show.
  hasSatellite: boolean;
}

export function useView3d(props: {
  on: boolean;
  theatre: string;
  mapVersion: number;
  extent: number[] | undefined;
  viewState: ViewState;
  onViewState: (v: ViewState) => void;
  host: RefObject<HTMLDivElement | null>;
  settings: Settings3d;
  style: Pick<GroundStyle, "forest" | "contours" | "roads" | "images">;
  buildings: boolean;
  /// Whether a drag at the pointer moves the map, not something on it.
  free: () => boolean;
  /// The wheel does something else now.
  wheelTaken: () => boolean;
  /// The height (exaggerated) of what is shown at a place, if not the ground.
  above: (east: number, north: number) => number | null;
  /// Go and look from here (a new object each time); `eye` above the ground.
  stand: { east: number; north: number; eye: number } | null;
}): View3d {
  const { on, theatre, mapVersion, extent, viewState, settings, host } = props;
  const ex = settings.exaggeration;
  const [size, setSize] = useState<[number, number]>([1000, 700]);
  useEffect(() => {
    const el = host.current;
    if (!el) return;
    const read = () => setSize([Math.max(el.clientWidth, 1), Math.max(el.clientHeight, 1)]);
    read();
    const o = new ResizeObserver(read);
    o.observe(el);
    return () => o.disconnect();
  }, [host]);

  // The map's files, and the tiles from them.
  const [ground, setGround] = useState<Ground3d | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [hasSatellite, setHasSatellite] = useState(false);
  const [opening, setOpening] = useState(false);
  const [count, setCount] = useState(0);
  const box = extent?.join();
  useEffect(() => {
    if (!on || !box) return;
    let made: Ground3d | null = null;
    let live = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const changed = () => {
      timer ??= setTimeout(() => {
        timer = undefined;
        if (live) setCount((c) => c + 1);
      }, 100);
    };
    const start = (detailed: boolean, why: string | null) => {
      if (!live) return;
      setOpening(false);
      setProblem(why);
      made = new Ground3d(theatre, mapVersion, detailed, box.split(",").map(Number), changed);
      setGround(made);
      setCount((c) => c + 1);
    };
    setOpening(true);
    api.open3d(theatre, localStorage.getItem(DCS_FOLDER)).then(
      (r) => {
        if (live) setHasSatellite(r.satellite);
        start(r.detailed, r.problem);
      },
      (e) => start(false, String(e)),
    );
    return () => {
      live = false;
      clearTimeout(timer);
      made?.close();
      setGround(null);
      setOpening(false);
      setProblem(null);
      setHasSatellite(false);
    };
  }, [on, theatre, mapVersion, box]);

  const heightAt = useCallback((e: number, n: number) => (ground ? ground.height(e, n) * ex : 0), [ground, ex]);

  // The camera. The flat map's view (also set from outside, to show a group)
  // becomes one with the last directions.
  const angles = useRef({ rotationX: 45, rotationOrbit: 0 });
  // Its height is not known before the ground is there: put it right then.
  const settling = useRef<{ stand: number | null } | null>(null);
  const camera = useMemo<Camera>(() => {
    if (isCamera(viewState)) return viewState;
    const [e, n] = viewState.target as number[];
    return { target: [e, n, heightAt(e, n)], zoom: viewState.zoom, ...angles.current };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [viewState]);
  if (on && isCamera(viewState)) angles.current = { rotationX: viewState.rotationX, rotationOrbit: viewState.rotationOrbit };
  const ref = useRef({ camera, size, heightAt, props });
  ref.current = { camera, size, heightAt, props };

  const move = useCallback((c: Camera, byHand = true) => {
    const { size, heightAt, props } = ref.current;
    if (byHand) settling.current = null;
    // Not into the ground.
    const eye = eyeOf(c, size[1]);
    const low = heightAt(eye[0], eye[1]) + 1.5 - eye[2];
    const next = low > 0 ? { ...c, target: add(c.target as Vec3, [0, 0, low]) } : c;
    ref.current.camera = next;
    props.onViewState(next);
  }, []);

  useEffect(() => {
    if (on && !isCamera(viewState)) {
      settling.current = { stand: null };
      const [e, n] = camera.target as Vec3;
      move({ ...camera, target: [e, n, props.above(e, n) ?? heightAt(e, n)] }, false);
    } else if (!on && isCamera(viewState)) {
      // Back to the flat map: the middle of what was seen.
      const { size } = ref.current;
      const c = retarget(viewState, size[1], (e, n) => (ground ? ground.height(e, n) * ex : 0));
      const [e, n] = c.target as number[];
      props.onViewState({ target: [e, n, 0], zoom: Math.min(Math.max(c.zoom, -12), 2) });
    }
  });

  const { stand } = props;
  useEffect(() => {
    if (!on || !stand) return;
    settling.current = { stand: stand.eye };
    const { size, heightAt, camera } = ref.current;
    const eye: Vec3 = [stand.east, stand.north, heightAt(stand.east, stand.north) + Math.max(stand.eye, 1.5)];
    move(cameraAt(eye, { rotationX: 4, rotationOrbit: camera.rotationOrbit }, 100, size[1]), false);
  }, [stand, on, move]);

  const lastEx = useRef(ex);
  useEffect(() => {
    const { camera, size, heightAt } = ref.current;
    if (!on) return;
    // Keep the height above the ground when that is stretched.
    if (lastEx.current !== ex) {
      const [e, n, z] = camera.target as Vec3;
      const g = heightAt(e, n);
      const before = (g / ex) * lastEx.current;
      lastEx.current = ex;
      return move({ ...camera, target: [e, n, z - before + g] }, false);
    }
    const s = settling.current;
    if (!s || !ground) return;
    if (s.stand != null) {
      const eye = eyeOf(camera, size[1]);
      const dz = heightAt(eye[0], eye[1]) + Math.max(s.stand, 1.5) - eye[2];
      if (Math.abs(dz) > 0.05) move({ ...camera, target: add(camera.target as Vec3, [0, 0, dz]) }, false);
    } else {
      const [e, n, z] = camera.target as Vec3;
      const g = ref.current.props.above(e, n) ?? heightAt(e, n);
      if (Math.abs(g - z) > 0.05) move({ ...camera, target: [e, n, g] }, false);
    }
    if (ground.shown.ground.length && !ground.busy) settling.current = null;
  }, [on, count, ex, ground, move]);

  // Tiles for the camera, at most every 80 ms.
  const looks = useMemo<Look[]>(
    () => [
      ...(props.buildings ? (["buildings"] as const) : []),
      ...(props.style.forest ? (["trees"] as const) : []),
      ...(settings.masts ? (["masts"] as const) : []),
      ...(settings.fences ? (["fences"] as const) : []),
      ...(settings.small ? (["small"] as const) : []),
    ],
    [props.buildings, props.style.forest, settings.masts, settings.fences, settings.small],
  );
  const [shown, setShown] = useState<Ground3d["shown"]>({ ground: [], things: [], images: new Map() });
  const satellite = settings.satellite && hasSatellite;
  const waiting = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => {
    if (!on || !ground) return;
    waiting.current ??= setTimeout(() => {
      waiting.current = undefined;
      const { camera, size } = ref.current;
      const eye = eyeOf(camera, size[1]);
      ground.update([eye[0], eye[1], eye[2] / ex], direction(camera), looks, satellite);
      setShown(ground.shown);
    }, 80);
  }, [on, ground, camera, size, ex, looks, satellite, count]);
  useEffect(
    () => () => {
      clearTimeout(waiting.current);
      waiting.current = undefined;
      setShown({ ground: [], things: [], images: new Map() });
    },
    [on, ground],
  );

  // Dragging, turning, zooming.
  useEffect(() => {
    const el = host.current;
    if (!on || !el) return;
    let drag: { button: "pan" | "turn"; x: number; y: number; grab: Vec3 | null; id: number; moved: boolean } | null = null;
    const local = (e: MouseEvent): [number, number] => {
      const r = el.getBoundingClientRect();
      return [e.clientX - r.left, e.clientY - r.top];
    };
    const onCanvas = (e: Event) => (e.target as HTMLElement).tagName === "CANVAS";
    const hit = (x: number, y: number) => {
      const { camera, size, heightAt } = ref.current;
      const eye = eyeOf(camera, size[1]);
      return atGround(eye, rayAt(camera, x, y, ...size), heightAt);
    };
    const down = (e: PointerEvent) => {
      if (!onCanvas(e)) return;
      (document.activeElement as HTMLElement | null)?.blur?.();
      const [x, y] = local(e);
      const turn = e.button === 2 || e.button === 1;
      if (!turn && (e.button !== 0 || !ref.current.props.free())) return;
      const button = turn || (e.shiftKey && e.button === 0) ? "turn" : "pan";
      drag = { button, x, y, grab: button === "pan" ? hit(x, y) : null, id: e.pointerId, moved: false };
      if (e.button === 1) e.preventDefault();
    };
    const onMove = (e: PointerEvent) => {
      if (!drag || e.pointerId !== drag.id) return;
      const [x, y] = local(e);
      const [dx, dy] = [x - drag.x, y - drag.y];
      if (!drag.moved && Math.hypot(dx, dy) < 4) return;
      const { camera, size, heightAt } = ref.current;
      if (!drag.moved && drag.button === "turn") {
        const eye = eyeOf(camera, size[1]);
        // Turn about the ground in the middle, or on the spot when low.
        ref.current.camera = retarget(camera, size[1], heightAt);
        drag.grab = eye[2] - heightAt(eye[0], eye[1]) < STANDING ? eye : null;
      }
      drag.moved = true;
      const c = ref.current.camera;
      if (drag.button === "turn") {
        [drag.x, drag.y] = [x, y];
        const standing = drag.grab;
        const rotationX = Math.min(90, Math.max(standing ? -60 : 2, c.rotationX + dy * 0.25));
        const rotationOrbit = (((c.rotationOrbit + dx * 0.25) % 360) + 360) % 360;
        const next = { ...c, rotationX, rotationOrbit };
        move(standing ? cameraAt(standing, next, distanceOf(c.zoom, size[1]), size[1]) : next);
        return;
      }
      const eye = eyeOf(c, size[1]);
      // The grabbed ground stays under the pointer. Near the horizon that
      // would be a leap: then only as far as there it can be 20 times the
      // camera's height.
      const g = drag.grab;
      const reach = Math.max(eye[2] - (g?.[2] ?? heightAt(eye[0], eye[1])), 5) * 20;
      const now = g && atLevel(eye, rayAt(c, x, y, ...size), g[2], reach);
      if (g && now) {
        [drag.x, drag.y] = [x, y];
        return move({ ...c, target: add(c.target as Vec3, [g[0] - now[0], g[1] - now[1], 0]) });
      }
      const b = (c.rotationOrbit * Math.PI) / 180;
      const k = (reach / 20 / size[1]) * 4;
      const [mx, my] = [x - drag.x, y - drag.y];
      [drag.x, drag.y] = [x, y];
      drag.grab = null;
      const by: Vec3 = [(-mx * Math.cos(b) + my * Math.sin(b)) * k, (mx * Math.sin(b) + my * Math.cos(b)) * k, 0];
      move({ ...c, target: add(c.target as Vec3, by) });
    };
    const up = (e: PointerEvent) => {
      if (drag?.id === e.pointerId) drag = null;
    };
    const wheel = (e: WheelEvent) => {
      if (!onCanvas(e) || ref.current.props.wheelTaken()) return;
      e.preventDefault();
      const { camera: c, size, heightAt } = ref.current;
      const eye = eyeOf(c, size[1]);
      const [x, y] = local(e);
      const ray = rayAt(c, x, y, ...size);
      const pivot = atGround(eye, ray, heightAt, 100_000) ?? add(eye, ray, Math.max(200, (eye[2] - heightAt(eye[0], eye[1])) * 4));
      const steps = Math.max(-3, Math.min(3, (e.deltaMode === 1 ? e.deltaY * 33 : e.deltaY) / 100));
      let factor = 1.2 ** steps;
      const d = Math.hypot(...add(pivot, eye, -1));
      if (factor < 1 && d * factor < 4) return;
      if (factor > 1) factor = Math.min(factor, Math.max(1, FAR / 1.5 / d));
      move(zoomAbout(c, pivot, factor));
    };
    const menu = (e: Event) => onCanvas(e) && e.preventDefault();
    // Flying with the keys.
    const pressed = new Set<string>();
    let frame = 0;
    let time = 0;
    const FLY = ["KeyW", "KeyA", "KeyS", "KeyD", "KeyQ", "KeyE", "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"];
    const fly = (now: number) => {
      const dt = Math.min(0.1, (now - time) / 1000);
      time = now;
      if (!pressed.size) return void (frame = 0);
      const { camera: c, size, heightAt } = ref.current;
      const eye = eyeOf(c, size[1]);
      const has = (...k: string[]) => (k.some((x) => pressed.has(x)) ? 1 : 0);
      const speed = Math.max(8, (eye[2] - heightAt(eye[0], eye[1])) * 1.2) * (pressed.has("Shift") ? 4 : 1);
      const b = (c.rotationOrbit * Math.PI) / 180;
      const ahead = has("KeyW", "ArrowUp") - has("KeyS", "ArrowDown");
      const side = has("KeyD", "ArrowRight") - has("KeyA", "ArrowLeft");
      const rise = (has("KeyE") - has("KeyQ")) * 0.6;
      const by: Vec3 = [ahead * Math.sin(b) + side * Math.cos(b), ahead * Math.cos(b) - side * Math.sin(b), rise];
      // Over hills at the same height above the ground.
      const g0 = heightAt(eye[0], eye[1]);
      const next = add(eye, by, speed * dt);
      const follow = ahead || side ? heightAt(next[0], next[1]) - g0 : 0;
      if (ahead || side || rise) move({ ...c, target: add(add(c.target as Vec3, by, speed * dt), [0, 0, follow]) });
      frame = requestAnimationFrame(fly);
    };
    const keyDown = (e: KeyboardEvent) => {
      const typing = ["INPUT", "TEXTAREA", "SELECT"].includes((e.target as HTMLElement).tagName);
      if (typing || e.ctrlKey || e.metaKey || e.altKey) return;
      if (e.key === "Shift") return void pressed.add("Shift");
      if (!FLY.includes(e.code)) return;
      e.preventDefault();
      pressed.add(e.code);
      if (!frame) {
        time = performance.now();
        frame = requestAnimationFrame(fly);
      }
    };
    const keyUp = (e: KeyboardEvent) => pressed.delete(e.key === "Shift" ? "Shift" : e.code);
    const blur = () => pressed.clear();
    el.addEventListener("pointerdown", down);
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
    el.addEventListener("wheel", wheel, { passive: false });
    el.addEventListener("contextmenu", menu);
    window.addEventListener("keydown", keyDown);
    window.addEventListener("keyup", keyUp);
    window.addEventListener("blur", blur);
    return () => {
      cancelAnimationFrame(frame);
      el.removeEventListener("pointerdown", down);
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", up);
      el.removeEventListener("wheel", wheel);
      el.removeEventListener("contextmenu", menu);
      window.removeEventListener("keydown", keyDown);
      window.removeEventListener("keyup", keyUp);
      window.removeEventListener("blur", blur);
    };
  }, [on, host, move]);

  const at = useCallback((x: number, y: number, level?: number | null): [number, number] | null => {
    const { camera, size, heightAt } = ref.current;
    const eye = eyeOf(camera, size[1]);
    const ray = rayAt(camera, x, y, ...size);
    const p = level != null ? atLevel(eye, ray, level) : atGround(eye, ray, heightAt);
    return p && [p[0], p[1]];
  }, []);
  const hidden = useCallback((p: Vec3, x: number, y: number) => {
    const { camera, size, heightAt } = ref.current;
    const eye = eyeOf(camera, size[1]);
    const far = Math.hypot(...add(p, eye, -1));
    const hit = atGround(eye, rayAt(camera, x, y, ...size), heightAt, far);
    return !!hit && Math.hypot(...add(hit, eye, -1)) < far * 0.95 - 10;
  }, []);

  const visibleLabels = useCallback(<L extends { text: string; dy: number }>(labels: L[], place: (l: L) => Vec3): L[] => {
    const { camera, size } = ref.current;
    const eye = eyeOf(camera, size[1]);
    const inView = labels.flatMap((l) => {
      const p = place(l);
      const s = pixelOf(camera, p, ...size);
      if (!s || s[0] < -50 || s[0] > size[0] + 50 || s[1] < -20 || s[1] > size[1] + 30) return [];
      const far = Math.hypot(...add(p, eye, -1));
      return far < 120_000 ? [{ l, x: s[0], y: s[1] + l.dy, far }] : [];
    });
    inView.sort((a, b) => a.far - b.far);
    const out: L[] = [];
    const taken: [number, number, number][] = [];
    for (const { l, x, y } of inView) {
      const half = l.text.length * 3.2 + 5;
      if (taken.some(([tx, ty, th]) => Math.abs(ty - y) < 16 && Math.abs(tx - x) < th + half)) continue;
      taken.push([x, y, half]);
      out.push(l);
      if (out.length >= 150) break;
    }
    return out;
  }, []);

  const { forest, contours, roads, images } = props.style;
  // Laying everything on the ground again takes a while: at most twice a
  // second while tiles come.
  const [version, setVersion] = useState(0);
  const versionTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const came = ground?.heights ?? 0;
  useEffect(() => {
    versionTimer.current ??= setTimeout(() => {
      versionTimer.current = undefined;
      setVersion((v) => v + 1);
    }, 500);
  }, [came, ground]);
  useEffect(() => () => {
    clearTimeout(versionTimer.current);
    versionTimer.current = undefined;
  }, []);
  const style = useMemo<GroundStyle>(
    () => ({
      exaggeration: ex,
      forestHeight: FOREST_HEIGHT,
      forestOpacity: settings.forestOpacity,
      forest,
      contours,
      roads,
      images,
    }),
    [ex, settings.forestOpacity, forest, contours, roads, images],
  );
  // New layer objects each time, as deck.gl wants them (their data stays): one
  // must not be used by two drawing contexts.
  const below: Layer[] = on
    ? [
        ...shown.ground.map(
          (tile) =>
            new GroundLayer({
              id: `ground-${tile.key}`,
              tile,
              part: "ground",
              style,
              satellite: shown.images.get(tile.key) ?? null,
            }),
        ),
        ...thingsLayers(shown.things, ex, []),
      ]
    : [];
  const forests: Layer[] =
    on && forest
      ? shown.ground
          .filter((t) => t.forest)
          .map(
            (tile) =>
              new GroundLayer({
                id: `forest-${tile.key}`,
                tile,
                part: "forest",
                style,
                satellite: shown.images.get(tile.key) ?? null,
              }),
          )
      : [];
  const eye = eyeOf(camera, size[1]);
  const above = on ? eye[2] - heightAt(eye[0], eye[1]) : 0;
  const near = Math.round(Math.log2(Math.max(above, 2)));
  const view = useMemo(() => {
    return on ? viewFor({ ...camera }, size[1], 2 ** near) : null;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [on, camera.zoom, size, near]);
  return {
    on,
    view,
    below,
    forests,
    ground: heightAt,
    version: on ? `${version}|${ex}` : "",
    at,
    hidden,
    visibleLabels,
    busy: on && (opening || !!ground?.busy),
    problem: on ? problem : null,
    hasSatellite,
  };
}
