// 3D view of a viewshed: the terrain around the observer, visible ground
// tinted green and hidden ground red. Orbit around the observer, or look
// around from its eye.
import { useEffect, useRef, useState } from "react";
import * as THREE from "three";
import { OrbitControls } from "three/examples/jsm/controls/OrbitControls.js";
import type { Viewshed } from "./los";
import { HIDDEN, SURFACE_WATER, VISIBLE } from "./los";

/// Most vertices along one side of the mesh.
const MAX_SIDE = 600;

type Mode = "orbit" | "eye";

function groundColor(h: number, water: boolean, out: THREE.Color) {
  if (water) return out.setRGB(0.25, 0.45, 0.7);
  // Lowland green to rock to snow.
  const t = Math.min(Math.max(h / 3000, 0), 1);
  if (h > 3200) return out.setRGB(0.92, 0.93, 0.95);
  return out.setRGB(0.42 + 0.25 * t, 0.55 - 0.1 * t, 0.32 + 0.12 * t);
}

/// The terrain mesh, in metres relative to the observer's ground point:
/// x east, y up, z south.
function buildMesh(v: Viewshed, exaggeration: number, tint: boolean) {
  const stride = Math.max(1, Math.ceil(v.n / MAX_SIDE));
  const side = Math.floor((v.n - 1) / stride) + 1;
  const positions = new Float32Array(side * side * 3);
  const colors = new Float32Array(side * side * 3);
  const half = (v.n - 1) / 2;
  const c = new THREE.Color();
  const green = new THREE.Color(0.15, 0.85, 0.25);
  const red = new THREE.Color(0.9, 0.15, 0.12);
  let lowest = Infinity;
  for (const h of v.heights) if (!Number.isNaN(h)) lowest = Math.min(lowest, h);
  if (!Number.isFinite(lowest)) lowest = 0;
  for (let r = 0; r < side; r++) {
    for (let col = 0; col < side; col++) {
      const sr = r * stride;
      const sc = col * stride;
      const i = sr * v.n + sc;
      const k = r * side + col;
      const h = Number.isNaN(v.heights[i]) ? lowest : v.heights[i];
      positions[k * 3] = (sc - half) * v.step;
      positions[k * 3 + 1] = (h - v.ground) * exaggeration;
      positions[k * 3 + 2] = (sr - half) * v.step;
      groundColor(h, SURFACE_WATER.has(v.surface[i]), c);
      if (tint) {
        const s = v.visible[i];
        if (s === VISIBLE) c.lerp(green, 0.45);
        else if (s === HIDDEN) c.lerp(red, 0.55);
        else c.multiplyScalar(0.6);
      }
      colors.set([c.r, c.g, c.b], k * 3);
    }
  }
  const indices = new Uint32Array((side - 1) * (side - 1) * 6);
  let n = 0;
  for (let r = 0; r < side - 1; r++) {
    for (let col = 0; col < side - 1; col++) {
      const a = r * side + col;
      const b = a + 1;
      const d = a + side;
      const e = d + 1;
      indices.set([a, d, b, b, d, e], n);
      n += 6;
    }
  }
  const geometry = new THREE.BufferGeometry();
  geometry.setAttribute("position", new THREE.BufferAttribute(positions, 3));
  geometry.setAttribute("color", new THREE.BufferAttribute(colors, 3));
  geometry.setIndex(new THREE.BufferAttribute(indices, 1));
  geometry.computeVertexNormals();
  return geometry;
}

export function Los3D(props: { viewshed: Viewshed; onClose: () => void }) {
  const { viewshed: v } = props;
  const host = useRef<HTMLDivElement>(null);
  const [mode, setMode] = useState<Mode>("orbit");
  const [exaggeration, setExaggeration] = useState(1);
  const [tint, setTint] = useState(true);
  const scene = useRef<{
    renderer: THREE.WebGLRenderer;
    scene: THREE.Scene;
    camera: THREE.PerspectiveCamera;
    controls: OrbitControls;
    terrain: THREE.Mesh;
    marker: THREE.Group;
  } | null>(null);

  // The renderer and scene, once.
  useEffect(() => {
    const el = host.current!;
    const renderer = new THREE.WebGLRenderer({ antialias: true });
    renderer.setPixelRatio(Math.min(window.devicePixelRatio, 2));
    el.appendChild(renderer.domElement);
    const s = new THREE.Scene();
    s.background = new THREE.Color(0.66, 0.8, 0.94);
    s.fog = new THREE.Fog(s.background, v.params.radius * 1.2, v.params.radius * 3);
    s.add(new THREE.HemisphereLight(0xdde8ff, 0x445533, 1.4));
    const sun = new THREE.DirectionalLight(0xffffff, 1.6);
    sun.position.set(-0.5, 1, 0.4);
    s.add(sun);
    const camera = new THREE.PerspectiveCamera(60, 1, 1, v.params.radius * 6);
    const controls = new OrbitControls(camera, renderer.domElement);
    controls.enableDamping = true;
    const terrain = new THREE.Mesh(new THREE.BufferGeometry(), new THREE.MeshLambertMaterial({ vertexColors: true }));
    s.add(terrain);
    const marker = new THREE.Group();
    s.add(marker);
    scene.current = { renderer, scene: s, camera, controls, terrain, marker };

    const resize = () => {
      const w = el.clientWidth;
      const h = el.clientHeight;
      renderer.setSize(w, h);
      camera.aspect = w / Math.max(h, 1);
      camera.updateProjectionMatrix();
    };
    resize();
    const ro = new ResizeObserver(resize);
    ro.observe(el);
    let frame = 0;
    const loop = () => {
      controls.update();
      renderer.render(s, camera);
      frame = requestAnimationFrame(loop);
    };
    loop();
    return () => {
      cancelAnimationFrame(frame);
      ro.disconnect();
      controls.dispose();
      terrain.geometry.dispose();
      renderer.dispose();
      el.removeChild(renderer.domElement);
      scene.current = null;
    };
  }, [v]);

  // Terrain and observer marker.
  useEffect(() => {
    const sc = scene.current;
    if (!sc) return;
    sc.terrain.geometry.dispose();
    sc.terrain.geometry = buildMesh(v, exaggeration, tint);
    sc.marker.clear();
    const eye = v.params.eye * exaggeration;
    const size = Math.max(v.step * 0.4, 20);
    const pole = new THREE.Mesh(
      new THREE.CylinderGeometry(size * 0.15, size * 0.15, Math.max(eye, 1), 8),
      new THREE.MeshBasicMaterial({ color: 0xffd400 }),
    );
    pole.position.y = Math.max(eye, 1) / 2;
    const head = new THREE.Mesh(new THREE.SphereGeometry(size * 0.5, 16, 12), new THREE.MeshBasicMaterial({ color: 0xffd400 }));
    head.position.y = eye;
    sc.marker.add(pole, head);
    sc.marker.visible = mode === "orbit";
  }, [v, exaggeration, tint, mode]);

  // Camera for the mode.
  useEffect(() => {
    const sc = scene.current;
    if (!sc) return;
    const { camera, controls } = sc;
    const eye = new THREE.Vector3(0, v.params.eye * exaggeration, 0);
    if (mode === "orbit") {
      controls.target.copy(eye);
      camera.position.set(0, v.params.radius * 0.35, v.params.radius * 0.6);
      camera.fov = 55;
      controls.rotateSpeed = 1;
      controls.enableZoom = true;
      controls.enablePan = true;
      controls.minDistance = 50;
      controls.maxDistance = v.params.radius * 3;
    } else {
      // Look around from the eye: the camera turns about a point just ahead.
      camera.position.copy(eye);
      controls.target.copy(eye).add(new THREE.Vector3(0, 0, -1));
      camera.fov = 60;
      controls.rotateSpeed = -0.35;
      controls.enableZoom = false;
      controls.enablePan = false;
      controls.minDistance = 0;
      controls.maxDistance = Infinity;
    }
    camera.updateProjectionMatrix();
    controls.update();
  }, [v, mode, exaggeration]);

  // Eye mode: the wheel zooms by narrowing the view.
  useEffect(() => {
    const el = host.current;
    if (!el || mode !== "eye") return;
    const wheel = (e: WheelEvent) => {
      const sc = scene.current;
      if (!sc) return;
      e.preventDefault();
      sc.camera.fov = Math.min(80, Math.max(5, sc.camera.fov * (e.deltaY > 0 ? 1.1 : 0.9)));
      sc.camera.updateProjectionMatrix();
    };
    el.addEventListener("wheel", wheel, { passive: false });
    return () => el.removeEventListener("wheel", wheel);
  }, [mode]);

  useEffect(() => {
    const key = (e: KeyboardEvent) => e.key === "Escape" && props.onClose();
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [props]);

  return (
    <div className="los-3d">
      <div className="los-3d-bar">
        <strong>Line of sight 3D</strong>
        <button className={mode === "orbit" ? "active" : undefined} onClick={() => setMode("orbit")} title="Drag to turn, wheel to zoom, right-drag to move">
          Around
        </button>
        <button className={mode === "eye" ? "active" : undefined} onClick={() => setMode("eye")} title="Drag to look around, wheel to zoom">
          From the eye
        </button>
        <label>
          <input type="checkbox" checked={tint} onChange={(e) => setTint(e.target.checked)} /> Visible / hidden
        </label>
        <label title="Exaggerate heights">
          Heights ×{" "}
          <select value={exaggeration} onChange={(e) => setExaggeration(Number(e.target.value))}>
            {[1, 1.5, 2, 3].map((x) => (
              <option key={x} value={x}>
                {x}
              </option>
            ))}
          </select>
        </label>
        <span className="note">
          Eye {Math.round(v.params.eye)} m above ground · looking for targets {v.params.target} m above ground
        </span>
        <span className="spacer" />
        <button onClick={props.onClose} title="Close (Esc)">
          Close
        </button>
      </div>
      <div className="los-3d-view" ref={host} />
    </div>
  );
}
