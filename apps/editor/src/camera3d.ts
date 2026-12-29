// The camera of the 3D view: deck.gl's orbit view state, with the point
// looked at (`target`), the zoom (pixels per metre there, as on the flat
// map), the pitch (`rotationX`, 90 straight down, 0 level) and the direction
// looked in (`rotationOrbit`, degrees clockwise from north).
import { OrbitView } from "@deck.gl/core";
import type { ViewState } from "./MapView";

export type Vec3 = [number, number, number];

export interface Camera extends ViewState {
  rotationX: number;
  rotationOrbit: number;
}

export const isCamera = (v: ViewState): v is Camera => typeof (v as Camera).rotationX === "number";

const FOVY = 50;
/// Distance of the camera from the target in view heights at zoom 0.
const FOCAL = 0.5 / Math.tan((FOVY * Math.PI) / 360);
const RAD = Math.PI / 180;
/// How far the view goes, metres.
export const FAR = 400_000;

export const distanceOf = (zoom: number, height: number) => (FOCAL * height) / 2 ** zoom;
export const zoomAt = (distance: number, height: number) => Math.log2((FOCAL * height) / distance);

export const add = (a: Vec3, b: Vec3, k = 1): Vec3 => [a[0] + b[0] * k, a[1] + b[1] * k, a[2] + b[2] * k];
const sub = (a: Vec3, b: Vec3): Vec3 => add(a, b, -1);

/// The direction the camera looks in.
export function direction(c: { rotationX: number; rotationOrbit: number }): Vec3 {
  const [p, b] = [c.rotationX * RAD, c.rotationOrbit * RAD];
  return [Math.cos(p) * Math.sin(b), Math.cos(p) * Math.cos(b), -Math.sin(p)];
}

export const eyeOf = (c: Camera, height: number): Vec3 =>
  add(c.target as Vec3, direction(c), -distanceOf(c.zoom, height));

/// A camera at `eye`, looking at a point `distance` ahead.
export const cameraAt = (eye: Vec3, look: { rotationX: number; rotationOrbit: number }, distance: number, height: number): Camera => ({
  target: add(eye, direction(look), distance),
  zoom: zoomAt(distance, height),
  rotationX: look.rotationX,
  rotationOrbit: ((look.rotationOrbit % 360) + 360) % 360,
});

/// The view for a camera: how near and far it draws follows from the
/// camera's height above the ground, in steps, so that the depth buffer is
/// fine enough.
export function viewFor(c: Camera, height: number, above: number): OrbitView {
  const step = 2 ** Math.round(Math.log2(Math.max(above, 2)));
  const perMetre = 2 ** c.zoom / height;
  return new OrbitView({
    id: "map",
    orbitAxis: "Z",
    fovy: FOVY,
    near: Math.min(Math.max(step * 0.15, 0.5), 2000) * perMetre,
    far: FAR * perMetre,
    controller: false,
  } as ConstructorParameters<typeof OrbitView>[0]);
}

/// The ray from the eye through a pixel (from the top left), as a unit vector.
export function rayAt(c: Camera, x: number, y: number, width: number, height: number): Vec3 {
  const f = direction(c);
  const b = c.rotationOrbit * RAD;
  const right: Vec3 = [Math.cos(b), -Math.sin(b), 0];
  const p = c.rotationX * RAD;
  const up: Vec3 = [Math.sin(p) * Math.sin(b), Math.sin(p) * Math.cos(b), Math.cos(p)];
  const k = 1 / (FOCAL * height);
  const v = add(add(f, right, (x - width / 2) * k), up, (height / 2 - y) * k);
  const len = Math.hypot(...v);
  return [v[0] / len, v[1] / len, v[2] / len];
}

/// Where a point is on the screen; none behind the camera.
export function pixelOf(c: Camera, p: Vec3, width: number, height: number): [number, number] | null {
  const v = sub(p, eyeOf(c, height));
  const dot = (a: Vec3) => a[0] * v[0] + a[1] * v[1] + a[2] * v[2];
  const [b, q] = [c.rotationOrbit * RAD, c.rotationX * RAD];
  const deep = dot(direction(c));
  if (deep <= 0) return null;
  const k = (FOCAL * height) / deep;
  const x = dot([Math.cos(b), -Math.sin(b), 0]) * k;
  const y = dot([Math.sin(q) * Math.sin(b), Math.sin(q) * Math.cos(b), Math.cos(q)]) * k;
  return [width / 2 + x, height / 2 - y];
}

/// Where a ray meets the level `z`; none when it does not within `max`.
export function atLevel(eye: Vec3, ray: Vec3, z: number, max = FAR): Vec3 | null {
  const t = (z - eye[2]) / ray[2];
  return Number.isFinite(t) && t > 0 && t < max ? add(eye, ray, t) : null;
}

/// Where a ray meets the ground, whose height is `ground(east, north)`.
export function atGround(eye: Vec3, ray: Vec3, ground: (e: number, n: number) => number, max = FAR): Vec3 | null {
  let before = 0;
  let t = 0;
  while (t < max) {
    const p = add(eye, ray, t);
    const above = p[2] - ground(p[0], p[1]);
    if (above <= 0) {
      // Between here and the last point: halve.
      let [lo, hi] = [before, t];
      for (let k = 0; k < 24 && hi - lo > 0.05; k++) {
        const m = (lo + hi) / 2;
        const q = add(eye, ray, m);
        if (q[2] > ground(q[0], q[1])) lo = m;
        else hi = m;
      }
      return add(eye, ray, hi);
    }
    // Above everything and going up: never.
    if (ray[2] >= 0 && p[2] > 9000) return null;
    before = t;
    t += Math.max(above * 0.4, t * 0.004, 1);
  }
  return null;
}

/// The camera moved so that everything is `factor` times as far from
/// `pivot` (below 1: closer).
export function zoomAbout(c: Camera, pivot: Vec3, factor: number): Camera {
  return { ...c, target: add(pivot, sub(c.target as Vec3, pivot), factor), zoom: c.zoom - Math.log2(factor) };
}

/// The same eye and direction, but turning about the ground in the middle of
/// the view instead of a point in front of or behind it.
export function retarget(c: Camera, height: number, ground: (e: number, n: number) => number): Camera {
  const eye = eyeOf(c, height);
  const hit = atGround(eye, direction(c), ground, 60_000);
  const d = hit ? Math.max(Math.hypot(...sub(hit, eye)), 20) : Math.min(distanceOf(c.zoom, height), 5000);
  return cameraAt(eye, c, d, height);
}
