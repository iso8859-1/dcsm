// deck.gl parts of the 3D view: the layer that draws a ground tile or its
// forests, and an extension for markers and lines on the ground.
import { Layer, LayerExtension, project32, type DefaultProps, type LayerContext, type UpdateParameters } from "@deck.gl/core";
import type { Buffer, Device, Texture } from "@luma.gl/core";
import { Model } from "@luma.gl/engine";
import type { GroundTile, Satellite } from "./ground3d";
import type { Overlay } from "./los";

export const SKY: [number, number, number] = [170, 192, 208];

/// How the ground looks.
export interface GroundStyle {
  exaggeration: number;
  /// Metres.
  forestHeight: number;
  forestOpacity: number;
  forest: boolean;
  contours: boolean;
  roads: boolean;
  /// Square images over the ground, all with the same centre, from the
  /// largest to the smallest (at most four; the smallest one counts).
  images: Overlay[];
}

const block = `\
layout(std140) uniform groundUniforms {
  vec4 imageHalf;
  vec4 imageCells;
  vec2 imageCentre;
  vec3 origin;
  float exaggeration;
  vec3 sky;
  float haze;
  float forestHeight;
  float opacity;
  float contours;
  float roads;
  float cover;
  vec3 satellite;
  float satellitePixel;
} ground;
`;

const groundUniforms = {
  name: "ground",
  vs: block,
  fs: block,
  uniformTypes: {
    imageHalf: "vec4<f32>",
    imageCells: "vec4<f32>",
    imageCentre: "vec2<f32>",
    origin: "vec3<f32>",
    exaggeration: "f32",
    sky: "vec3<f32>",
    haze: "f32",
    forestHeight: "f32",
    opacity: "f32",
    contours: "f32",
    roads: "f32",
    cover: "f32",
    // Its south-west corner from the tile's, and 1 / its side; 0 for none.
    satellite: "vec3<f32>",
    satellitePixel: "f32",
  },
} as const;

const vs = `\
#version 300 es
#define SHADER_NAME ground-vertex
in vec3 positions;
in vec4 info;
out vec3 vNormal;
out float vHeight;
out float vCover;
out vec2 vImage;
out vec2 vSatellite;
out float vFar;
flat out int vKind;
void main(void) {
  vKind = int(info.z * 255.0 + 0.5);
  float up = vKind >= 5 ? info.w * ground.forestHeight : 0.0;
  vec2 n = (info.xy * 255.0 - 128.0) / 127.0;
  vNormal = vec3(n, sqrt(max(0.0, 1.0 - dot(n, n))));
  vHeight = positions.z;
  vCover = info.w;
  vImage = positions.xy - ground.imageCentre;
  vSatellite = (positions.xy - ground.satellite.xy) * ground.satellite.z;
  // Relative to the point looked at, for precision.
  vec3 p = vec3(positions.xy, positions.z * ground.exaggeration + up) + ground.origin;
  gl_Position = project_common_position_to_clipspace(vec4(p, 1.0));
  vFar = gl_Position.w * ground.haze;
}
`;

const fs = `\
#version 300 es
#define SHADER_NAME ground-fragment
precision highp float;
uniform sampler2D overlay;
uniform sampler2D picture;
in vec3 vNormal;
in float vHeight;
in float vCover;
in vec2 vImage;
in vec2 vSatellite;
in float vFar;
flat in int vKind;
out vec4 fragColor;

float lineAt(float h, float slope, float interval) {
  float d = abs(fract(h / interval - 0.5) - 0.5) * interval / slope;
  return 1.0 - smoothstep(0.5, 1.5, d);
}

void main(void) {
  float slope = fwidth(vHeight);
  vec3 land = mix(vec3(0.855, 0.870, 0.665), vec3(0.80, 0.755, 0.62), smoothstep(600.0, 1800.0, vHeight));
  land = mix(land, vec3(0.95, 0.955, 0.965), smoothstep(2600.0, 3600.0, vHeight));
  vec3 trees = vec3(0.265, 0.49, 0.31);
  vec4 image = ground.satellite.z > 0.0 ? texture(picture, vSatellite) : vec4(0.0);
  // DCS lights it up: it is dark and pale as it is.
  vec3 seen = max(mix(vec3(dot(image.rgb, vec3(0.3, 0.6, 0.1))), image.rgb, 1.25), 0.0);
  land = mix(land, pow(seen, vec3(0.8)) * 1.25, image.a);
  trees = mix(trees, trees * 0.35 + land * 0.5, image.a);
  vec3 color = land;
  // The image shows forests, and close up roads, by itself.
  if (vKind == 0) color = mix(land, trees, vCover * ground.cover * (1.0 - image.a));
  else if (vKind == 1) color = mix(vec3(0.32, 0.565, 0.82), vec3(0.24, 0.40, 0.53), image.a);
  else if (vKind == 2) color = mix(land, vec3(0.655, 0.625, 0.62), ground.roads);
  else if (vKind == 3) color = mix(land, vec3(0.47, 0.41, 0.39), ground.roads);
  else if (vKind == 4) color = mix(vec3(0.47, 0.475, 0.49), land, image.a * step(ground.satellitePixel, 10.0));
  else color = vKind == 5 ? trees : trees * 0.95;

  vec3 normal = normalize(vec3(vNormal.xy * ground.exaggeration, vNormal.z));
  float light = dot(normal, normalize(vec3(-0.5, 0.45, 0.75)));
  float shade = vKind == 1 ? 1.0 : 0.62 + 0.5 * max(light, 0.0);
  color *= shade;

  if (ground.contours > 0.5 && vKind != 1 && vKind != 6 && slope > 1e-5) {
    // Every 10 m, farther away every 50 or 200 m; each fifth one stronger.
    float interval = slope < 2.5 ? 10.0 : slope < 12.0 ? 50.0 : 200.0;
    float minor = lineAt(vHeight, slope, interval) * 0.38 * (1.0 - smoothstep(0.15, 0.3, slope / interval));
    float major = lineAt(vHeight, slope, interval * 5.0) * 0.75 * (1.0 - smoothstep(0.6, 1.2, slope / interval));
    color = mix(color, vec3(0.36, 0.25, 0.15), max(minor, major) * (vKind == 5 ? 0.5 : 1.0));
  }
  // The images lie side by side in the texture, each as wide as the largest.
  float away = max(abs(vImage.x), abs(vImage.y));
  for (int i = 3; i >= 0; i--) {
    float size = ground.imageHalf[i];
    if (away >= size) continue;
    int cells = int(ground.imageCells[i]);
    ivec2 cell = ivec2(vec2(size + vImage.x, size - vImage.y) / (2.0 * size) * float(cells));
    int width = textureSize(overlay, 0).x / 4;
    vec4 t = texelFetch(overlay, clamp(cell, ivec2(0), ivec2(cells - 1)) + ivec2(i * width, 0), 0);
    color = mix(color, t.rgb, t.a);
    break;
  }
  color = mix(color, ground.sky, 1.0 - exp(-vFar * vFar));
  fragColor = vec4(color, ground.opacity);
}
`;

/// The overlay images side by side as one texture for all tiles.
const textures = new WeakMap<Device, { images: Overlay[]; texture: Texture }>();
function textureFor(device: Device, images: Overlay[]): Texture {
  const old = textures.get(device);
  if (old && (old.images === images || !images.length)) return old.texture;
  const height = Math.max(1, ...images.map((o) => o.canvas.width));
  const width = 4 * height;
  const data = new Uint8Array(width * height * 4);
  images.forEach(({ canvas }, i) => {
    const n = canvas.width;
    const from = canvas.getContext("2d")!.getImageData(0, 0, n, n).data;
    for (let r = 0; r < n; r++) data.set(from.subarray(r * n * 4, (r + 1) * n * 4), (r * width + i * height) * 4);
  });
  const texture = device.createTexture({
    width,
    height,
    format: "rgba8unorm",
    data,
    sampler: { minFilter: "nearest", magFilter: "nearest", addressModeU: "clamp-to-edge", addressModeV: "clamp-to-edge" },
  });
  // The old one may still be bound in this frame.
  if (old) setTimeout(() => old.texture.destroy(), 1000);
  textures.set(device, { images, texture });
  return texture;
}

/// The satellite images on the graphics card: ground and forest of a tile
/// share one, and a large one may lie on several tiles.
const images = new WeakMap<Device, Map<Satellite, { texture: Texture; users: number }>>();
/// Every graphics card of a PC can; the plain ground is shown if not.
const canShow = (device: Device) => device.isTextureFormatSupported("bc1-rgba-unorm");
function takeImage(device: Device, image: Satellite): Texture {
  let all = images.get(device);
  if (!all) images.set(device, (all = new Map()));
  let it = all.get(image);
  if (!it) {
    const texture = device.createTexture({
      width: image.size,
      height: image.size,
      format: "bc1-rgba-unorm",
      mipLevels: image.levels.length,
      sampler: {
        minFilter: "linear",
        magFilter: "linear",
        mipmapFilter: "linear",
        maxAnisotropy: 8,
        addressModeU: "clamp-to-edge",
        addressModeV: "clamp-to-edge",
      },
    });
    image.levels.forEach((data, mipLevel) => {
      const n = image.size >> mipLevel;
      texture.writeData(data, { mipLevel, width: n, height: n });
    });
    all.set(image, (it = { texture, users: 0 }));
  }
  it.users++;
  return it.texture;
}
function dropImage(device: Device, image: Satellite) {
  const all = images.get(device);
  const it = all?.get(image);
  if (!it || --it.users > 0) return;
  all!.delete(image);
  it.texture.destroy();
}

type GroundProps = { tile: GroundTile; part: "ground" | "forest"; style: GroundStyle; satellite: Satellite | null };

const defaultProps: DefaultProps<GroundProps> = {
  tile: { type: "object", value: null as unknown as GroundTile, compare: false },
  part: "ground",
  style: { type: "object", value: null as unknown as GroundStyle, compare: false },
  satellite: { type: "object", value: null, compare: false },
};

export class GroundLayer extends Layer<GroundProps> {
  static layerName = "GroundLayer";
  static defaultProps = defaultProps;
  declare state: { model?: Model; buffers?: Buffer[]; image?: { of: Satellite; texture: Texture } };

  getShaders() {
    return super.getShaders({ vs, fs, modules: [project32, groundUniforms] });
  }

  initializeState() {
    // No attributes per object.
    this.getAttributeManager()?.remove(["instancePickingColors"]);
  }

  updateState(params: UpdateParameters<this>) {
    super.updateState(params);
    const { props, oldProps } = params;
    this.setImage(props.satellite);
    if (props.tile === oldProps.tile && props.part === oldProps.part && this.state.model) return;
    this.free();
    const { device } = this.context;
    const part = props.part === "forest" ? props.tile.forest : props.tile;
    if (!part || !part.indices.length) return;
    const vertices = device.createBuffer({ data: part.vertices });
    const indices = device.createBuffer({ usage: 0x0010 /* INDEX */ | 0x0008, data: part.indices });
    const model = new Model(device, {
      ...this.getShaders(),
      id: this.props.id,
      topology: "triangle-list",
      bufferLayout: [
        {
          name: "vertices",
          byteStride: 16,
          attributes: [
            { attribute: "positions", format: "float32x3", byteOffset: 0 },
            { attribute: "info", format: "unorm8x4", byteOffset: 12 },
          ],
        },
      ],
      attributes: { vertices },
      indexBuffer: indices,
      vertexCount: part.indices.length,
      isInstanced: false,
      parameters: { depthWriteEnabled: true, depthCompare: "less-equal", cullMode: "none" },
    } as ConstructorParameters<typeof Model>[1]);
    this.setState({ model, buffers: [vertices, indices] });
  }

  private setImage(next: Satellite | null) {
    const { device } = this.context;
    const old = this.state.image;
    if ((old?.of ?? null) === next) return;
    // The next one first: it may be the same texture.
    this.state.image = next && canShow(device) ? { of: next, texture: takeImage(device, next) } : undefined;
    if (old) dropImage(device, old.of);
  }

  private free() {
    this.state.model?.destroy();
    for (const b of this.state.buffers ?? []) b.destroy();
    this.state.model = undefined;
    this.state.buffers = undefined;
  }

  finalizeState(context: LayerContext) {
    super.finalizeState(context);
    this.free();
    this.setImage(null);
  }

  draw() {
    const { model } = this.state;
    if (!model) return;
    const { viewport, device, renderPass } = this.context;
    const { tile, style, part } = this.props;
    // As deck.gl's shaders: positions relative to the rounded target.
    const [x, y, z] = viewport.position.map(Math.fround);
    const { images } = style;
    const { image } = this.state;
    const plain = textureFor(device, images);
    const b = images[0]?.bounds ?? [0, 0, 0, 0];
    const four = (f: (o: Overlay) => number) => [0, 1, 2, 3].map((i) => (images[i] ? f(images[i]) : 0));
    model.shaderInputs.setProps({
      ground: {
        origin: [tile.west - x, tile.south - y, -(z || 0)],
        exaggeration: style.exaggeration,
        forestHeight: style.forestHeight,
        opacity: part === "forest" ? style.forestOpacity : 1,
        contours: style.contours ? 1 : 0,
        roads: style.roads ? 1 : 0,
        cover: style.forest ? 0.9 : 0,
        sky: SKY.map((v) => v / 255),
        // Haze over about 150 km.
        haze: viewport.height / viewport.scale / 150_000,
        imageHalf: four((o) => (o.bounds[2] - o.bounds[0]) / 2),
        imageCells: four((o) => o.canvas.width),
        imageCentre: [(b[0] + b[2]) / 2 - tile.west, (b[1] + b[3]) / 2 - tile.south],
        satellite: image
          ? [image.of.west - tile.west, image.of.south - tile.south, 1 / image.of.side]
          : [0, 0, 0],
        satellitePixel: image?.of.pixel ?? 0,
        overlay: plain,
        picture: image?.texture ?? plain,
      },
    } as never);
    model.draw(renderPass);
  }
}

/// For markers, texts and lines on the ground: drawn as if a little closer,
/// so that the ground they stand on does not cover them (hills in front
/// do); markers and texts as large on the screen near and far.
export class OnGround extends LayerExtension<{ closer: number; marker: boolean }> {
  static extensionName = "OnGround";
  static defaultProps = {};
  getShaders(this: Layer, extension: OnGround) {
    const { closer, marker } = extension.opts;
    const k = (1 / (1 - closer) - 1).toFixed(6);
    return {
      inject: {
        "vs:DECKGL_FILTER_GL_POSITION": `position.z -= max(0.0, position.w - position.z) * ${k};`,
        ...(marker ? { "vs:DECKGL_FILTER_SIZE": "size.xy *= gl_Position.w / project.focalDistance;" } : {}),
      },
    };
  }
}
