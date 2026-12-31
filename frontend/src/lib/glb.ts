/* eslint-disable @typescript-eslint/no-non-null-assertion -- index arithmetic inside bounds checked first */
// A GLB file read without a 3D engine: what it holds, and a still picture of it. The
// engine is loaded only when someone opens the view (`modelScene.ts`).

export type GlbProblem = 'broken' | 'external' | 'compressed' | 'tooLarge' | 'noWebgl';

export class GlbError extends Error {
  problem: GlbProblem;
  constructor(problem: GlbProblem) {
    super(problem);
    this.problem = problem;
  }
}

export const problemOf = (error: unknown): GlbProblem => (error instanceof GlbError ? error.problem : 'broken');

/** What the view opens. A still is drawn by itself only for less. */
export const VIEW_BYTES = 200_000_000;
export const STILL_BYTES = 40_000_000;
const STILL_TRIANGLES = 500_000;
/** Work of one still: values read, every copy counted, then pixels looked at. */
const STILL_VALUES = 6_000_000;
const STILL_PIXELS = 40_000_000;
/** What a file may make the page reserve, whatever its own size. */
const GEOMETRY_BYTES = 400_000_000;
const VIEW_TEXELS = 16 * 4096 * 4096;
const STILL_TEXELS = 4 * 4096 * 4096;
/** Far above any real scene: a file cannot make its own tree endless. */
const MAX_VISITS = 20_000;

interface Primitive { mode?: number; indices?: number; material?: number; attributes?: Record<string, number> }
interface GltfNode {
  mesh?: number; children?: number[]; matrix?: number[]; translation?: number[]; rotation?: number[]; scale?: number[];
}
interface Gltf {
  scene?: number;
  scenes?: { nodes?: number[] }[];
  nodes?: GltfNode[];
  meshes?: { primitives: Primitive[] }[];
  accessors?: { bufferView?: number; byteOffset?: number; componentType: number; count: number; type: string; normalized?: boolean; sparse?: unknown }[];
  bufferViews?: { buffer: number; byteOffset?: number; byteLength: number; byteStride?: number }[];
  buffers?: { uri?: string }[];
  images?: { uri?: string; bufferView?: number; mimeType?: string }[];
  textures?: { source?: number }[];
  materials?: { pbrMetallicRoughness?: { baseColorFactor?: number[]; baseColorTexture?: { index: number; texCoord?: number } } }[];
  extensionsRequired?: string[];
}

export interface Glb { json: Gltf; bin: DataView }

export function readGlb(bytes: ArrayBuffer): Glb {
  const view = new DataView(bytes);
  if (bytes.byteLength < 20 || view.getUint32(0, true) !== 0x46546c67 || view.getUint32(4, true) !== 2) throw new GlbError('broken');
  const end = view.getUint32(8, true);
  if (end > bytes.byteLength) throw new GlbError('broken');
  let json: Gltf | null = null;
  let bin = new DataView(new ArrayBuffer(0));
  for (let at = 12; at + 8 <= end;) {
    const length = view.getUint32(at, true);
    const kind = view.getUint32(at + 4, true);
    if (at + 8 + length > end) throw new GlbError('broken');
    if (kind === 0x4e4f534a && !json) {
      try {
        json = JSON.parse(new TextDecoder().decode(new Uint8Array(bytes, at + 8, length))) as Gltf;
      } catch {
        throw new GlbError('broken');
      }
    } else if (kind === 0x004e4942) {
      bin = new DataView(bytes, at + 8, length);
    }
    at += 8 + length;
  }
  return checked(json, bin);
}

/** The triangles of a file too large for a still: only its description is read. */
export async function trianglesOfHead(file: Blob): Promise<number> {
  const start = new DataView(await file.slice(0, 20).arrayBuffer());
  if (start.byteLength < 20 || start.getUint32(0, true) !== 0x46546c67 || start.getUint32(16, true) !== 0x4e4f534a) throw new GlbError('broken');
  const length = start.getUint32(12, true);
  if (length > STILL_BYTES) throw new GlbError('tooLarge');
  try {
    return trianglesOf({ json: JSON.parse(await file.slice(20, 20 + length).text()) as Gltf, bin: start });
  } catch (error) {
    throw error instanceof GlbError ? error : new GlbError('broken');
  }
}

const whole = (value: number | undefined, least = 0) => value === undefined || (Number.isSafeInteger(value) && value >= least);
const SIZES: Record<number, number> = { 5120: 1, 5121: 1, 5122: 2, 5123: 2, 5125: 4, 5126: 4 };
const PARTS: Record<string, number> = { SCALAR: 1, VEC2: 2, VEC3: 3, VEC4: 4, MAT2: 4, MAT3: 9, MAT4: 16 };

/** Every place and count the file announces, before anything is reserved for it. */
function checkPlaces(json: Gltf, bin: DataView) {
  const views = json.bufferViews ?? [];
  for (const view of views) {
    const inside = view.buffer !== 0 || json.buffers?.[0]?.uri !== undefined
      || (view.byteOffset ?? 0) + view.byteLength <= bin.byteLength;
    if (!whole(view.byteOffset) || !whole(view.byteStride, 1) || !whole(view.byteLength, 1) || view.byteLength === undefined || !inside) {
      throw new GlbError('broken');
    }
  }
  let reserved = 0;
  for (const accessor of json.accessors ?? []) {
    const item = (SIZES[accessor.componentType] ?? 0) * (PARTS[accessor.type] ?? 0);
    const view = accessor.bufferView === undefined ? null : views[accessor.bufferView];
    if (!item || accessor.count === undefined || !whole(accessor.count, 1) || !whole(accessor.byteOffset) || view === undefined) throw new GlbError('broken');
    const step = view?.byteStride ?? item;
    if (view && (step < item || (accessor.byteOffset ?? 0) + step * (accessor.count - 1) + item > view.byteLength)) throw new GlbError('broken');
    reserved += step * accessor.count;
  }
  if (reserved > GEOMETRY_BYTES) throw new GlbError('tooLarge');
}

/** Width times height from the first bytes. An unknown format counts as a large picture. */
export function texelsOf(bytes: Uint8Array): number {
  const at = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const says = (from: number, mark: string) => bytes.length >= from + mark.length && [...mark].every((c, i) => bytes[from + i] === c.charCodeAt(0));
  if (says(1, 'PNG') && bytes.length >= 24) return at.getUint32(16) * at.getUint32(20);
  if (says(0, 'RIFF') && says(8, 'WEBP') && bytes.length >= 30) {
    const small = (from: number) => at.getUint16(from, true);
    if (says(12, 'VP8X')) return (1 + small(24) + bytes[26]! * 65536) * (1 + small(27) + bytes[29]! * 65536);
    if (says(12, 'VP8L')) return (1 + (at.getUint32(21, true) & 0x3fff)) * (1 + ((at.getUint32(21, true) >>> 14) & 0x3fff));
    return (small(26) & 0x3fff) * (small(28) & 0x3fff);
  }
  if (bytes[0] === 0xff && bytes[1] === 0xd8) {
    for (let from = 2; from + 9 < bytes.length && bytes[from] === 0xff;) {
      const mark = bytes[from + 1]!;
      if (mark >= 0xc0 && mark <= 0xcf && ![0xc4, 0xc8, 0xcc].includes(mark)) return at.getUint16(from + 5) * at.getUint16(from + 7);
      // A run of filling bytes before a mark.
      from += mark === 0xff ? 1 : 2 + at.getUint16(from + 2);
    }
  }
  return 4096 * 4096;
}

function pictureBytes({ json, bin }: Glb, image: { uri?: string; bufferView?: number }): Uint8Array {
  if (image.uri !== undefined) {
    const [head, body = ''] = image.uri.split(',', 2);
    return head!.endsWith(';base64') ? Uint8Array.from(atob(body), c => c.charCodeAt(0)) : new Uint8Array(0);
  }
  const view = json.bufferViews?.[image.bufferView ?? -1];
  if (!view) throw new GlbError('broken');
  return view.buffer === 0 && json.buffers?.[0]?.uri === undefined
    ? new Uint8Array(bin.buffer, bin.byteOffset + (view.byteOffset ?? 0), view.byteLength) : new Uint8Array(0);
}

function checkPictures(glb: Glb, images: { uri?: string; bufferView?: number }[], most: number) {
  let texels = 0;
  for (const image of images) texels += texelsOf(pictureBytes(glb, image));
  if (texels > most) throw new GlbError('tooLarge');
}

function checked(json: Gltf | null, bin: DataView): Glb {
  if (!json || typeof json !== 'object') throw new GlbError('broken');
  // Nothing outside the file is ever asked for.
  const outside = [...(json.buffers ?? []), ...(json.images ?? [])].some(part => part.uri !== undefined && !/^data:/i.test(part.uri));
  if (outside) throw new GlbError('external');
  if (json.extensionsRequired?.some(name => /draco|meshopt|basisu/i.test(name))) throw new GlbError('compressed');
  const glb = { json, bin };
  try {
    checkPlaces(json, bin);
    checkPictures(glb, json.images ?? [], VIEW_TEXELS);
  } catch (error) {
    // A list that is not one, a missing part: the description is wrong.
    throw error instanceof GlbError ? error : new GlbError('broken');
  }
  return glb;
}

type Matrix = number[];
const IDENTITY: Matrix = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1];

function times(a: Matrix, b: Matrix): Matrix {
  const out: Matrix = [];
  for (let column = 0; column < 4; column += 1) {
    for (let row = 0; row < 4; row += 1) {
      let sum = 0;
      for (let k = 0; k < 4; k += 1) sum += a[k * 4 + row]! * b[column * 4 + k]!;
      out.push(sum);
    }
  }
  return out;
}

function placeOf(node: GltfNode): Matrix {
  if (node.matrix) return node.matrix;
  const [x, y, z, w] = node.rotation ?? [0, 0, 0, 1];
  const [sx, sy, sz] = node.scale ?? [1, 1, 1];
  const [tx, ty, tz] = node.translation ?? [0, 0, 0];
  return [
    (1 - 2 * (y! * y! + z! * z!)) * sx!, 2 * (x! * y! + z! * w!) * sx!, 2 * (x! * z! - y! * w!) * sx!, 0,
    2 * (x! * y! - z! * w!) * sy!, (1 - 2 * (x! * x! + z! * z!)) * sy!, 2 * (y! * z! + x! * w!) * sy!, 0,
    2 * (x! * z! + y! * w!) * sz!, 2 * (y! * z! - x! * w!) * sz!, (1 - 2 * (x! * x! + y! * y!)) * sz!, 0,
    tx!, ty!, tz!, 1,
  ];
}

function eachPart(json: Gltf, see: (part: Primitive, place: Matrix) => void) {
  const roots = json.scenes?.[json.scene ?? 0]?.nodes ?? json.nodes?.map((_, index) => index) ?? [];
  let visits = 0;
  const walk = (index: number, above: Matrix) => {
    visits += 1;
    const node = json.nodes?.[index];
    if (!node || visits > MAX_VISITS) throw new GlbError('broken');
    const place = times(above, placeOf(node));
    if (node.mesh !== undefined) json.meshes?.[node.mesh]?.primitives.forEach(part => see(part, place));
    node.children?.forEach(child => walk(child, place));
  };
  try {
    roots.forEach(root => walk(root, IDENTITY));
  } catch (error) {
    // A tree that holds itself ends here, by count or by depth.
    throw error instanceof GlbError ? error : new GlbError('broken');
  }
}

const cornersOf = (json: Gltf, part: Primitive) => json.accessors?.[part.indices ?? part.attributes?.['POSITION'] ?? -1]?.count ?? 0;

export function trianglesOf({ json }: Glb): number {
  let total = 0;
  eachPart(json, part => {
    const mode = part.mode ?? 4;
    const corners = cornersOf(json, part);
    if (mode === 4) total += Math.floor(corners / 3);
    else if (mode === 5 || mode === 6) total += Math.max(0, corners - 2);
  });
  return total;
}

const WIDTHS: Record<string, number> = { SCALAR: 1, VEC2: 2, VEC3: 3, VEC4: 4 };

function numbers({ json, bin }: Glb, index: number): { values: Float64Array; width: number } {
  const accessor = json.accessors?.[index];
  const view = json.bufferViews?.[accessor?.bufferView ?? -1];
  const width = WIDTHS[accessor?.type ?? ''];
  // Sparse values and buffers written inside the JSON are left to the engine.
  if (!accessor || !view || !width || accessor.sparse || view.buffer !== 0 || json.buffers?.[0]?.uri !== undefined) throw new GlbError('broken');
  const [bytes, read, top] = ({
    5120: [1, at => bin.getInt8(at), 127], 5121: [1, at => bin.getUint8(at), 255],
    5122: [2, at => bin.getInt16(at, true), 32767], 5123: [2, at => bin.getUint16(at, true), 65535],
    5125: [4, at => bin.getUint32(at, true), 1], 5126: [4, at => bin.getFloat32(at, true), 1],
  } as Record<number, [number, (at: number) => number, number]>)[accessor.componentType] ?? [0, () => 0, 1];
  const step = view.byteStride || bytes * width;
  const start = (view.byteOffset ?? 0) + (accessor.byteOffset ?? 0);
  // Before anything is reserved: a count the file does not hold.
  if (!bytes || accessor.count < 1 || start + step * (accessor.count - 1) + bytes * width > bin.byteLength) throw new GlbError('broken');
  const values = new Float64Array(accessor.count * width);
  for (let item = 0; item < accessor.count; item += 1) {
    for (let part = 0; part < width; part += 1) {
      const value = read(start + item * step + part * bytes);
      values[item * width + part] = accessor.normalized ? value / top : value;
    }
  }
  return { values, width };
}

export interface Texture { width: number; height: number; data: Uint8ClampedArray }

/** Refuse a still that would hold the page, before reading its shapes or its pictures. */
function checkStill(glb: Glb) {
  if (trianglesOf(glb) > STILL_TRIANGLES) throw new GlbError('tooLarge');
  let values = 0;
  eachPart(glb.json, part => {
    const count = (index: number | undefined) => glb.json.accessors?.[index ?? -1]?.count ?? 0;
    const slot = glb.json.materials?.[part.material ?? -1]?.pbrMetallicRoughness?.baseColorTexture;
    values += count(part.attributes?.['POSITION']) * 3 + count(part.indices) + count(part.attributes?.[`TEXCOORD_${slot?.texCoord ?? 0}`]) * 4;
    if (values > STILL_VALUES) throw new GlbError('tooLarge');
  });
}

/** The model seen a little from the side and from above, as RGBA. */
export function drawModel(glb: Glb, width: number, height: number, textureOf: (image: number) => Texture | undefined): Uint8ClampedArray {
  checkStill(glb);
  const [yaw, pitch] = [-0.6, 0.4];
  const parts: { at: Float64Array; order: Float64Array | null; uv: Float64Array | null; tint: number[]; texture: Texture | undefined }[] = [];
  const low = [Infinity, Infinity];
  const high = [-Infinity, -Infinity];
  eachPart(glb.json, (part, m) => {
    const position = part.attributes?.['POSITION'];
    if ((part.mode ?? 4) !== 4 || position === undefined) return;
    const { values, width: size } = numbers(glb, position);
    if (size !== 3) throw new GlbError('broken');
    const at = new Float64Array(values.length);
    for (let i = 0; i < values.length; i += 3) {
      const [x, y, z] = [values[i]!, values[i + 1]!, values[i + 2]!];
      const wx = m[0]! * x + m[4]! * y + m[8]! * z + m[12]!;
      const wy = m[1]! * x + m[5]! * y + m[9]! * z + m[13]!;
      const wz = m[2]! * x + m[6]! * y + m[10]! * z + m[14]!;
      const sx = wx * Math.cos(yaw) + wz * Math.sin(yaw);
      const deep = wz * Math.cos(yaw) - wx * Math.sin(yaw);
      const sy = wy * Math.cos(pitch) - deep * Math.sin(pitch);
      at.set([sx, sy, deep * Math.cos(pitch) + wy * Math.sin(pitch)], i);
      low[0] = Math.min(low[0]!, sx); high[0] = Math.max(high[0]!, sx);
      low[1] = Math.min(low[1]!, sy); high[1] = Math.max(high[1]!, sy);
    }
    const look = glb.json.materials?.[part.material ?? -1]?.pbrMetallicRoughness;
    const slot = look?.baseColorTexture;
    const coordinates = part.attributes?.[`TEXCOORD_${slot?.texCoord ?? 0}`];
    const image = slot && glb.json.textures?.[slot.index]?.source;
    parts.push({
      at,
      order: part.indices === undefined ? null : numbers(glb, part.indices).values,
      uv: coordinates === undefined ? null : numbers(glb, coordinates).values,
      tint: (look?.baseColorFactor ?? [0.8, 0.8, 0.8]).map(value => value ** (1 / 2.2)),
      texture: image === undefined ? undefined : textureOf(image),
    });
  });
  const span = Math.max((high[0]! - low[0]!) / width, (high[1]! - low[1]!) / height) * 1.1;
  if (!Number.isFinite(span) || span <= 0) throw new GlbError('broken');
  const out = new Uint8ClampedArray(width * height * 4);
  const depth = new Float64Array(width * height).fill(-Infinity);
  const px = (x: number) => width / 2 + (x - (low[0]! + high[0]!) / 2) / span;
  const py = (y: number) => height / 2 - (y - (low[1]! + high[1]!) / 2) / span;
  let looked = 0;
  for (const { at, order, uv, tint, texture } of parts) {
    const corners = order ? order.length : at.length / 3;
    for (let corner = 0; corner + 2 < corners; corner += 3) {
      const [a, b, c] = [0, 1, 2].map(k => (order ? order[corner + k]! : corner + k)) as [number, number, number];
      if (Math.max(a, b, c) * 3 + 2 >= at.length) throw new GlbError('broken');
      const [ax, ay, az] = [at[a * 3]!, at[a * 3 + 1]!, at[a * 3 + 2]!];
      const [bx, by, bz] = [at[b * 3]!, at[b * 3 + 1]!, at[b * 3 + 2]!];
      const [cx, cy, cz] = [at[c * 3]!, at[c * 3 + 1]!, at[c * 3 + 2]!];
      // The face's direction, turned to the eye: both sides are drawn.
      const n = [(by - ay) * (cz - az) - (bz - az) * (cy - ay), (bz - az) * (cx - ax) - (bx - ax) * (cz - az), (bx - ax) * (cy - ay) - (by - ay) * (cx - ax)];
      const long = Math.hypot(n[0]!, n[1]!, n[2]!) * (n[2]! < 0 ? -1 : 1);
      if (!long) continue;
      const light = 0.75 + 0.65 * Math.max(0, (n[0]! * -0.4 + n[1]! * 0.6 + n[2]! * 0.69) / long);
      const [x0, y0, x1, y1, x2, y2] = [px(ax), py(ay), px(bx), py(by), px(cx), py(cy)];
      const area = (x1 - x0) * (y2 - y0) - (x2 - x0) * (y1 - y0);
      if (!area) continue;
      const bottom = Math.min(height - 1, Math.floor(Math.max(y0, y1, y2)));
      const right = Math.min(width - 1, Math.floor(Math.max(x0, x1, x2)));
      const top = Math.max(0, Math.ceil(Math.min(y0, y1, y2) - 0.5));
      const left = Math.max(0, Math.ceil(Math.min(x0, x1, x2) - 0.5));
      looked += Math.max(0, bottom - top + 1) * Math.max(0, right - left + 1);
      if (looked > STILL_PIXELS) throw new GlbError('tooLarge');
      for (let y = top; y <= bottom; y += 1) {
        for (let x = left; x <= right; x += 1) {
          const [qx, qy] = [x + 0.5, y + 0.5];
          const v = ((qx - x0) * (y2 - y0) - (x2 - x0) * (qy - y0)) / area;
          const w = ((x1 - x0) * (qy - y0) - (qx - x0) * (y1 - y0)) / area;
          const u = 1 - v - w;
          if (u < -1e-9 || v < -1e-9 || w < -1e-9) continue;
          const z = u * az + v * bz + w * cz;
          const pixel = y * width + x;
          if (z <= depth[pixel]!) continue;
          let color = [255, 255, 255];
          if (texture && uv) {
            const wrap = (value: number, size: number) => Math.min(size - 1, Math.floor((value - Math.floor(value)) * size));
            const tx = wrap(u * uv[a * 2]! + v * uv[b * 2]! + w * uv[c * 2]!, texture.width);
            const ty = wrap(u * uv[a * 2 + 1]! + v * uv[b * 2 + 1]! + w * uv[c * 2 + 1]!, texture.height);
            const from = (ty * texture.width + tx) * 4;
            // A hole of the texture (a leaf's edge) shows what is behind.
            if (texture.data[from + 3]! < 128) continue;
            color = [texture.data[from]!, texture.data[from + 1]!, texture.data[from + 2]!];
          }
          depth[pixel] = z;
          // Dark materials are lifted, as the view's lights do; white stays white.
          const shade = (k: number) => 255 * ((color[k]! / 255) * tint[k]!) ** 0.75 * light;
          out.set([shade(0), shade(1), shade(2), 255], pixel * 4);
        }
      }
    }
  }
  return out;
}

async function textures(glb: Glb): Promise<(image: number) => Texture | undefined> {
  const { json } = glb;
  const used = new Set((json.materials ?? []).map(material => {
    const slot = material.pbrMetallicRoughness?.baseColorTexture;
    return slot ? json.textures?.[slot.index]?.source : undefined;
  }));
  const pictures = [...used].flatMap(index => json.images?.[index ?? -1] ?? []);
  checkPictures(glb, pictures, STILL_TEXELS);
  const found = new Map<number, Texture>();
  for (const index of used) {
    const image = json.images?.[index ?? -1];
    if (index === undefined || !image) continue;
    const bytes = pictureBytes(glb, image).slice();
    const picture = await createImageBitmap(new Blob([bytes], { type: image.mimeType ?? '' }), { resizeWidth: 512, resizeHeight: 512 });
    const canvas = document.createElement('canvas');
    canvas.width = canvas.height = 512;
    const pen = canvas.getContext('2d', { willReadFrequently: true });
    pen?.drawImage(picture, 0, 0);
    picture.close();
    if (pen) found.set(index, { width: 512, height: 512, data: pen.getImageData(0, 0, 512, 512).data });
  }
  return image => found.get(image);
}

/** Draw the still picture of a model on a canvas. */
export async function drawStill(glb: Glb, canvas: HTMLCanvasElement): Promise<void> {
  checkStill(glb);
  const pixels = drawModel(glb, canvas.width, canvas.height, await textures(glb));
  const pen = canvas.getContext('2d');
  if (!pen) throw new GlbError('broken');
  const picture = pen.createImageData(canvas.width, canvas.height);
  picture.data.set(pixels);
  pen.putImageData(picture, 0, 0);
}
