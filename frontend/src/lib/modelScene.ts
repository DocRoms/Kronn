// The 3D view of a GLB file. Imported on a click only: it brings the 3D engine.
import {
  ACESFilmicToneMapping, Box3, Color, Group, LoadingManager, Mesh, MeshBasicMaterial, PerspectiveCamera, PMREMGenerator,
  Scene, Spherical, Texture, Vector3, WebGLRenderer, type Material,
} from 'three';
import { OrbitControls } from 'three/examples/jsm/controls/OrbitControls.js';
import { RoomEnvironment } from 'three/examples/jsm/environments/RoomEnvironment.js';
import { GLTFLoader } from 'three/examples/jsm/loaders/GLTFLoader.js';
import { GlbError, readGlb, VIEW_BYTES } from './glb';

const BACKGROUNDS = { light: 0xf4f4f2, dark: 0x1b1d21 };

export interface ModelScene {
  /** Width, height and depth, in the file's unit (metres in glTF). */
  size: [number, number, number];
  setBackground: (background: keyof typeof BACKGROUNDS) => void;
  setEdges: (shown: boolean) => void;
  /** Turn by angles in radians, and come closer below 1. */
  move: (across: number, up: number, zoom: number) => void;
  reset: () => void;
  close: () => void;
}

function release(material: Material) {
  for (const value of Object.values(material)) {
    if (value instanceof Texture) {
      (value.image as { close?: () => void } | null)?.close?.();
      value.dispose();
    }
  }
  material.dispose();
}

export async function openModel(host: HTMLElement, bytes: ArrayBuffer, onLost: () => void): Promise<ModelScene> {
  if (bytes.byteLength > VIEW_BYTES) throw new GlbError('tooLarge');
  readGlb(bytes);
  let renderer: WebGLRenderer;
  try {
    renderer = new WebGLRenderer({ antialias: true });
  } catch {
    throw new GlbError('noWebgl');
  }
  const scene = new Scene();
  const edges = new Group();
  const wire = new MeshBasicMaterial({ color: 0x2f7bff, wireframe: true });
  // What was opened on the way, given back the same on a close and on a failure.
  const opened: (() => void)[] = [() => wire.dispose()];
  const freeAll = () => {
    for (const free of opened.splice(0).reverse()) free();
    scene.traverse(item => {
      if (!(item instanceof Mesh)) return;
      item.geometry.dispose();
      (Array.isArray(item.material) ? item.material : [item.material]).forEach(release);
    });
    renderer.dispose();
    // The browser keeps few contexts: give this one back now.
    renderer.forceContextLoss();
    renderer.domElement.remove();
  };
  try {
    const manager = new LoadingManager();
    // `readGlb` refused addresses already; the engine is not trusted to agree.
    manager.setURLModifier(url => (/^(?:blob|data):/i.test(url) ? url : 'data:,'));
    const model = (await new GLTFLoader(manager).parseAsync(bytes, '')).scene;
    scene.add(model);
    model.updateMatrixWorld(true);
    const box = new Box3().setFromObject(model);
    const size = box.getSize(new Vector3());
    const reach = size.length() / 2;
    if (box.isEmpty() || !Number.isFinite(reach) || reach <= 0) throw new GlbError('broken');
    const middle = box.getCenter(new Vector3());

    const maker = new PMREMGenerator(renderer);
    opened.push(() => maker.dispose());
    const room = new RoomEnvironment();
    opened.push(() => room.dispose());
    const light = maker.fromScene(room, 0.04);
    opened.push(() => light.dispose());
    scene.environment = light.texture;
    renderer.toneMapping = ACESFilmicToneMapping;
    renderer.setPixelRatio(Math.min(window.devicePixelRatio, 2));

    const camera = new PerspectiveCamera(40, 1, reach / 100, reach * 100);
    const controls = new OrbitControls(camera, renderer.domElement);
    opened.push(() => controls.dispose());
    controls.enablePan = false;
    controls.minDistance = reach * 0.4;
    controls.maxDistance = reach * 12;
    controls.target.copy(middle);
    // Drawn when something changes, never in a loop: a still view costs nothing.
    const draw = () => renderer.render(scene, camera);
    const reset = () => {
      const far = reach / Math.sin((camera.fov * Math.PI) / 360) / Math.min(1, camera.aspect);
      camera.position.copy(middle).add(new Vector3().setFromSpherical(new Spherical(far, 1.17, 0.6)));
      controls.update();
      draw();
    };
    const fit = () => {
      const { clientWidth, clientHeight } = host;
      if (!clientWidth || !clientHeight) return;
      renderer.setSize(clientWidth, clientHeight);
      camera.aspect = clientWidth / clientHeight;
      camera.updateProjectionMatrix();
      draw();
    };
    controls.addEventListener('change', draw);
    renderer.domElement.addEventListener('webglcontextlost', onLost);
    opened.push(() => renderer.domElement.removeEventListener('webglcontextlost', onLost));
    host.append(renderer.domElement);
    const watch = new ResizeObserver(fit);
    opened.push(() => watch.disconnect());
    watch.observe(host);
    fit();
    reset();

    return {
      size: [size.x, size.y, size.z],
      setBackground: background => {
        scene.background = new Color(BACKGROUNDS[background]);
        draw();
      },
      setEdges: shown => {
        if (shown && !edges.children.length) {
          model.traverse(item => {
            if (!(item instanceof Mesh)) return;
            const lines = new Mesh(item.geometry, wire);
            lines.matrixAutoUpdate = false;
            lines.matrix.copy(item.matrixWorld);
            edges.add(lines);
          });
        }
        if (shown) scene.add(edges);
        else scene.remove(edges);
        draw();
      },
      move: (across, up, zoom) => {
        const from = new Spherical().setFromVector3(camera.position.clone().sub(middle));
        from.theta += across;
        from.phi = Math.min(Math.PI - 0.05, Math.max(0.05, from.phi - up));
        from.radius = Math.min(controls.maxDistance, Math.max(controls.minDistance, from.radius * zoom));
        camera.position.copy(middle).add(new Vector3().setFromSpherical(from));
        controls.update();
        draw();
      },
      reset,
      close: freeAll,
    };
  } catch (error) {
    freeAll();
    throw error instanceof GlbError ? error : new GlbError('broken');
  }
}
