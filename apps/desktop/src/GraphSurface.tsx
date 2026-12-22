import { useLayoutEffect, useMemo, useRef, useState } from "react";
import { graphGeometry, hitNode, type PositionedRow, type Triangle } from "./graphGeometry";

export type Renderer = "canvas" | "webgl";
type Draw = (canvas: HTMLCanvasElement, width: number, height: number, triangles: Triangle[]) => void;

function fit(canvas: HTMLCanvasElement, width: number, height: number) {
  const scale = Math.min(window.devicePixelRatio || 1, 3);
  const pixels = Math.max(1, Math.round(width * scale));
  const lines = Math.max(1, Math.round(height * scale));
  if (canvas.width !== pixels) canvas.width = pixels;
  if (canvas.height !== lines) canvas.height = lines;
}

const drawCanvas: Draw = (canvas, width, height, triangles) => {
  const context = canvas.getContext("2d");
  if (!context || !width || !height) return;
  fit(canvas, width, height);
  context.setTransform(canvas.width / width, 0, 0, canvas.height / height, 0, 0);
  context.clearRect(0, 0, width, height);
  for (const triangle of triangles) {
    const [a, b, c] = triangle.points;
    context.fillStyle = `rgb(${triangle.color.join(",")})`;
    context.beginPath();
    context.moveTo(...a);
    context.lineTo(...b);
    context.lineTo(...c);
    context.closePath();
    context.fill();
  }
};

function webgl(gl: WebGLRenderingContext) {
  const program = gl.createProgram();
  const vertex = gl.createShader(gl.VERTEX_SHADER);
  const fragment = gl.createShader(gl.FRAGMENT_SHADER);
  const buffer = gl.createBuffer();
  const dispose = () => {
    gl.deleteShader(vertex);
    gl.deleteShader(fragment);
    gl.deleteProgram(program);
    gl.deleteBuffer(buffer);
  };
  if (!program || !vertex || !fragment || !buffer) {
    dispose();
    return null;
  }
  gl.shaderSource(vertex, `
    attribute vec2 position;
    attribute vec3 shade;
    varying vec3 color;
    void main() { gl_Position = vec4(position, 0.0, 1.0); color = shade; }
  `);
  gl.shaderSource(fragment, `
    precision mediump float;
    varying vec3 color;
    void main() { gl_FragColor = vec4(color, 1.0); }
  `);
  gl.compileShader(vertex);
  gl.compileShader(fragment);
  gl.attachShader(program, vertex);
  gl.attachShader(program, fragment);
  gl.linkProgram(program);
  const position = gl.getAttribLocation(program, "position");
  const shade = gl.getAttribLocation(program, "shade");
  if (!gl.getProgramParameter(program, gl.LINK_STATUS) || position < 0 || shade < 0) {
    dispose();
    return null;
  }
  const draw: Draw = (canvas, width, height, triangles) => {
    if (!width || !height || gl.isContextLost()) return;
    fit(canvas, width, height);
    const vertices = new Float32Array(triangles.length * 15);
    let offset = 0;
    for (const { points, color } of triangles) {
      for (const [x, y] of points) {
        vertices[offset++] = x * 2 / width - 1;
        vertices[offset++] = 1 - y * 2 / height;
        vertices[offset++] = color[0] / 255;
        vertices[offset++] = color[1] / 255;
        vertices[offset++] = color[2] / 255;
      }
    }
    gl.viewport(0, 0, canvas.width, canvas.height);
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.useProgram(program);
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
    gl.bufferData(gl.ARRAY_BUFFER, vertices, gl.DYNAMIC_DRAW);
    gl.enableVertexAttribArray(position);
    gl.vertexAttribPointer(position, 2, gl.FLOAT, false, 20, 0);
    gl.enableVertexAttribArray(shade);
    gl.vertexAttribPointer(shade, 3, gl.FLOAT, false, 20, 8);
    gl.drawArrays(gl.TRIANGLES, 0, vertices.length / 5);
  };
  return { draw, dispose };
}

export function GraphSurface({ rows, selection, width, height, rowHeight, spacing, pan, renderer, select }: {
  rows: PositionedRow[];
  selection: string | undefined;
  width: number;
  height: number;
  rowHeight: number;
  spacing: number;
  pan: number;
  renderer: Renderer;
  select: (row: number) => void;
}) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const gpuCanvas = useRef<HTMLCanvasElement>(null);
  const gpu = useRef<ReturnType<typeof webgl>>(null);
  const [gpuReady, setGpuReady] = useState(false);
  const [environment, setEnvironment] = useState(() => ({
    dark: window.matchMedia("(prefers-color-scheme: dark)").matches,
    dpr: window.devicePixelRatio,
  }));
  useLayoutEffect(() => {
    const theme = window.matchMedia("(prefers-color-scheme: dark)");
    const update = () => setEnvironment({ dark: theme.matches, dpr: window.devicePixelRatio });
    theme.addEventListener("change", update);
    window.addEventListener("resize", update);
    return () => {
      theme.removeEventListener("change", update);
      window.removeEventListener("resize", update);
    };
  }, []);
  const geometry = useMemo(() => graphGeometry(rows, selection, rowHeight, spacing, pan, width, environment.dark),
    [rows, selection, rowHeight, spacing, pan, width, environment.dark]);

  useLayoutEffect(() => {
    const element = gpuCanvas.current;
    if (!element || renderer !== "webgl") return;
    const initialize = () => {
      const gl = element.getContext("webgl", { alpha: true });
      gpu.current = gl && !gl.isContextLost() ? webgl(gl) : null;
      setGpuReady(gpu.current !== null);
    };
    const lost = (event: Event) => {
      event.preventDefault();
      gpu.current = null;
      setGpuReady(false);
    };
    element.addEventListener("webglcontextlost", lost);
    element.addEventListener("webglcontextrestored", initialize);
    initialize();
    return () => {
      element.removeEventListener("webglcontextlost", lost);
      element.removeEventListener("webglcontextrestored", initialize);
      gpu.current?.dispose();
      gpu.current = null;
      setGpuReady(false);
    };
  }, [renderer]);

  const active = renderer === "webgl" && gpuReady ? "webgl" : "canvas";
  useLayoutEffect(() => {
    if (active === "webgl" && gpu.current && gpuCanvas.current) {
      gpu.current.draw(gpuCanvas.current, width, height, geometry.triangles);
    } else if (canvas.current) {
      drawCanvas(canvas.current, width, height, geometry.triangles);
    }
  }, [active, width, height, geometry, environment.dpr]);

  return (
    <div className="graph-surface" data-renderer={active} style={{ width }} aria-hidden="true"
      onClick={(event) => {
        const box = event.currentTarget.getBoundingClientRect();
        const row = hitNode(geometry.nodes, event.clientX - box.left, event.clientY - box.top);
        if (row !== undefined) select(row);
      }}>
      <canvas ref={canvas} hidden={active !== "canvas"} />
      <canvas ref={gpuCanvas} hidden={active !== "webgl"} />
    </div>
  );
}