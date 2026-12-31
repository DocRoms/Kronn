import { describe, expect, it } from 'vitest';
import { drawModel, problemOf, readGlb, texelsOf, trianglesOf, trianglesOfHead, type Texture } from '../glb';

/** A GLB file from its two parts, padded as the format asks. */
function glb(json: object, bin: ArrayBuffer = new ArrayBuffer(0)): ArrayBuffer {
  const text = new TextEncoder().encode(JSON.stringify(json));
  const jsonLength = Math.ceil(text.length / 4) * 4;
  const out = new Uint8Array(12 + 8 + jsonLength + 8 + bin.byteLength).fill(0x20);
  const view = new DataView(out.buffer);
  view.setUint32(0, 0x46546c67, true);
  view.setUint32(4, 2, true);
  view.setUint32(8, out.length, true);
  view.setUint32(12, jsonLength, true);
  view.setUint32(16, 0x4e4f534a, true);
  out.set(text, 20);
  view.setUint32(20 + jsonLength, bin.byteLength, true);
  view.setUint32(24 + jsonLength, 0x004e4942, true);
  out.set(new Uint8Array(bin), 28 + jsonLength);
  return out.buffer;
}

/** A square of two triangles facing the front, with texture coordinates. */
const corners = new Float32Array([-1, -1, 0, 1, -1, 0, 1, 1, 0, -1, -1, 0, 1, 1, 0, -1, 1, 0, 0, 1, 1, 1, 1, 0, 0, 1, 1, 0, 0, 0]);
const square = (more: object = {}) => ({
  scenes: [{ nodes: [0] }],
  nodes: [{ mesh: 0 }],
  meshes: [{ primitives: [{ attributes: { POSITION: 0, TEXCOORD_0: 1 }, material: 0 }] }],
  materials: [{ pbrMetallicRoughness: { baseColorFactor: [1, 0, 0, 1] } }],
  accessors: [
    { bufferView: 0, componentType: 5126, count: 6, type: 'VEC3' },
    { bufferView: 0, byteOffset: 72, componentType: 5126, count: 6, type: 'VEC2' },
  ],
  bufferViews: [{ buffer: 0, byteLength: 120 }],
  buffers: [{ byteLength: 120 }],
  ...more,
});
const problem = (run: () => unknown) => {
  try {
    run();
  } catch (error) {
    return problemOf(error);
  }
  return null;
};
const pixel = (data: Uint8ClampedArray, width: number, x: number, y: number) => [...data.slice((y * width + x) * 4, (y * width + x) * 4 + 4)];

describe('a GLB file without a 3D engine', () => {
  it('counts the triangles of every copy of a mesh', () => {
    expect(trianglesOf(readGlb(glb(square(), corners.buffer)))).toBe(2);
    const twice = square({ nodes: [{ mesh: 0, children: [1] }, { mesh: 0, translation: [3, 0, 0] }] });
    expect(trianglesOf(readGlb(glb(twice, corners.buffer)))).toBe(4);
  });

  it('draws it in its colour, on nothing', () => {
    const data = drawModel(readGlb(glb(square(), corners.buffer)), 40, 30, () => undefined);
    const [red, green, blue, alpha] = pixel(data, 40, 20, 15);
    expect(red).toBeGreaterThan(80);
    expect([green, blue, alpha]).toEqual([0, 0, 255]);
    expect(pixel(data, 40, 0, 0)).toEqual([0, 0, 0, 0]);
  });

  it('puts the texture the right way round', () => {
    const texture: Texture = { width: 2, height: 1, data: new Uint8ClampedArray([255, 255, 255, 255, 0, 0, 0, 255]) };
    const json = square({
      materials: [{ pbrMetallicRoughness: { baseColorTexture: { index: 0 }, baseColorFactor: [1, 1, 1, 1] } }],
      textures: [{ source: 0 }],
    });
    const data = drawModel(readGlb(glb(json, corners.buffer)), 40, 30, () => texture);
    expect(pixel(data, 40, 15, 15)[0]).toBeGreaterThan(80);
    expect(pixel(data, 40, 25, 15)[0]).toBe(0);
  });

  it('says why a file is not shown', () => {
    expect(problem(() => readGlb(new TextEncoder().encode('not a model, only some text').buffer))).toBe('broken');
    expect(problem(() => readGlb(glb(square(), corners.buffer).slice(0, 200)))).toBe('broken');
    expect(problem(() => readGlb(glb(square({ images: [{ uri: 'https://example.org/a.png' }] }))))).toBe('external');
    expect(problem(() => readGlb(glb(square({ buffers: [{ uri: 'model.bin' }] }))))).toBe('external');
    expect(problem(() => readGlb(glb(square({ extensionsRequired: ['KHR_draco_mesh_compression'] }))))).toBe('compressed');
  });

  it('stops on a tree that holds itself and on counts the file does not hold', () => {
    const loop = readGlb(glb(square({ nodes: [{ mesh: 0, children: [0] }] }), corners.buffer));
    expect(problem(() => trianglesOf(loop))).toBe('broken');
    const wide = readGlb(glb(square({ nodes: [{ children: Array.from({ length: 200 }, () => 1) }, { children: Array.from({ length: 200 }, () => 2) }, { mesh: 0 }] }), corners.buffer));
    expect(problem(() => trianglesOf(wide))).toBe('broken');
    const huge = square();
    huge.accessors[0]!.count = 1_000_000;
    expect(problem(() => drawModel(readGlb(glb(huge, corners.buffer)), 4, 4, () => undefined))).toBe('broken');
  });

  it('checks every place the file announces before reserving anything', () => {
    const read = (more: object) => problem(() => readGlb(glb(square(more), corners.buffer)));
    const at = (over: object) => ({ accessors: [{ bufferView: 0, componentType: 5126, count: 6, type: 'VEC3', ...over }] });
    expect(read({ bufferViews: [{ buffer: 0, byteOffset: 4, byteLength: 120 }] })).toBe('broken');
    expect(read({ bufferViews: [{ buffer: 0, byteOffset: -4, byteLength: 120 }] })).toBe('broken');
    expect(read({ bufferViews: [{ buffer: 0, byteLength: 120, byteStride: 8 }] })).toBe('broken');
    // Inside the file, outside its own part.
    expect(read({ bufferViews: [{ buffer: 0, byteLength: 60 }] })).toBe('broken');
    expect(read(at({ count: 1.5 }))).toBe('broken');
    expect(read(at({ byteOffset: -12 }))).toBe('broken');
    expect(read(at({ bufferView: 9 }))).toBe('broken');
    expect(read({ accessors: 'none' })).toBe('broken');
    expect(read({ accessors: [{ componentType: 5126, count: 100_000_000, type: 'VEC3' }] })).toBe('tooLarge');
    const cut = glb(square(), corners.buffer);
    new DataView(cut).setUint32(8, cut.byteLength + 4, true);
    expect(problem(() => readGlb(cut))).toBe('broken');
  });

  it('reads the size of a picture without opening it', () => {
    const png = new Uint8Array(24);
    png.set([0x89, 0x50, 0x4e, 0x47]);
    new DataView(png.buffer).setUint32(16, 30_000);
    new DataView(png.buffer).setUint32(20, 30_000);
    expect(texelsOf(png)).toBe(900_000_000);
    const jpeg = new Uint8Array([0xff, 0xd8, 0xff, 0xe0, 0, 4, 1, 1, 0xff, 0xc0, 0, 17, 8, 2, 0, 4, 0, 3, 0, 0]);
    expect(texelsOf(jpeg)).toBe(512 * 1024);
    const uri = `data:image/png;base64,${btoa(String.fromCharCode(...png))}`;
    expect(problem(() => readGlb(glb(square({ images: [{ uri }] }), corners.buffer)))).toBe('tooLarge');
  });

  it('gives up a still that would hold the page', () => {
    const many = (count: number, over: object = {}) => square({
      scenes: [{ nodes: Array.from({ length: count }, (_, index) => index) }],
      nodes: Array.from({ length: count }, () => ({ mesh: 0 })), ...over,
    });
    // Full-size squares on top of each other: few triangles, too many pixels.
    expect(problem(() => drawModel(readGlb(glb(many(900), corners.buffer)), 480, 360, () => undefined))).toBe('tooLarge');
  });

  it('counts the texture coordinates too: two triangles may announce millions', () => {
    const json = square({
      accessors: [{ bufferView: 0, componentType: 5126, count: 6, type: 'VEC3' }, { bufferView: 1, componentType: 5120, count: 2_000_000, type: 'VEC2' }],
      bufferViews: [{ buffer: 0, byteLength: 120 }, { buffer: 0, byteLength: 4_000_000 }],
    });
    const bin = new Uint8Array(4_000_000);
    bin.set(new Uint8Array(corners.buffer));
    expect(problem(() => drawModel(readGlb(glb(json, bin.buffer)), 4, 4, () => undefined))).toBe('tooLarge');
  });

  it('counts the triangles of a large file from its description', async () => {
    expect(await trianglesOfHead(new Blob([glb(square(), corners.buffer)]))).toBe(2);
    await expect(trianglesOfHead(new Blob(['not a model, only some text']))).rejects.toMatchObject({ problem: 'broken' });
  });
});
