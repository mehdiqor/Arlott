import type { GraphRow, Lane } from "./graphBridge";

export type Color = readonly [number, number, number];
type Point = readonly [number, number];
export interface Triangle { points: readonly [Point, Point, Point]; color: Color }
export interface GraphNode { row: number; x: number; y: number; radius: number }
export interface PositionedRow { row: GraphRow; index: number; top: number; incoming?: number[] }

const light: Color[] = [[38, 92, 121], [139, 67, 76], [42, 108, 82], [110, 77, 144], [141, 81, 24]];
const dark: Color[] = [[144, 200, 226], [247, 157, 168], [132, 211, 166], [206, 171, 244], [247, 184, 120]];

export function graphGeometry(
  rows: PositionedRow[], selected: string | undefined, rowHeight: number,
  spacing: number, pan: number, width: number, darkTheme: boolean,
) {
  const triangles: Triangle[] = [];
  const nodes: GraphNode[] = [];
  const palette = darkTheme ? dark : light;
  const neutral: Color = darkTheme ? [174, 194, 204] : [84, 102, 112];
  const surface: Color = darkTheme ? [32, 50, 60] : [252, 253, 255];
  const x = (lane: Lane) => 13 + lane.column * spacing - pan;
  const color = (lane: Lane) => palette[lane.color % palette.length] ?? neutral;
  const triangle = (a: Point, b: Point, c: Point, color: Color) => triangles.push({ points: [a, b, c], color });
  const line = (x1: number, y1: number, x2: number, y2: number, shade: Color, thickness = 2) => {
    if (Math.max(x1, x2) < 0 || Math.min(x1, x2) > width) return;
    const length = Math.hypot(x2 - x1, y2 - y1);
    if (length === 0) return;
    const dx = (y1 - y2) * thickness / (2 * length);
    const dy = (x2 - x1) * thickness / (2 * length);
    const a: Point = [x1 + dx, y1 + dy], b: Point = [x1 - dx, y1 - dy];
    const c: Point = [x2 - dx, y2 - dy], d: Point = [x2 + dx, y2 + dy];
    triangle(a, b, c, shade);
    triangle(a, c, d, shade);
  };
  const circle = (center: Point, radius: number, shade: Color) => {
    for (let index = 0; index < 12; index++) {
      const angle = index * Math.PI / 6;
      const next = (index + 1) * Math.PI / 6;
      triangle(center, [center[0] + radius * Math.cos(angle), center[1] + radius * Math.sin(angle)],
        [center[0] + radius * Math.cos(next), center[1] + radius * Math.sin(next)], shade);
    }
  };

  let incoming: Lane[] = [];
  let previousIndex = -2;
  for (const item of rows) {
    const { row, index, top } = item;
    const center = top + rowHeight / 2;
    const bottom = top + rowHeight;
    const column = x(row.lane);
    if (index !== previousIndex + 1) incoming = [];
    for (const lane of row.through) line(x(lane), top, x(lane), bottom, color(lane));
    if (incoming.some((lane) => lane.column === row.lane.column) || item.incoming?.includes(row.lane.column)) {
      line(column, top, column, center, color(row.lane));
    }
    let terminal = 0;
    for (const parent of row.parents) {
      if (parent.lane) {
        const target = x(parent.lane);
        line(column, center, target, bottom, color(parent.lane));
      } else {
        const target = column + 5 + Math.min(terminal++, 4) * 4;
        for (let segment = 0; segment < 3; segment++) {
          const start = segment / 3, end = start + 0.16;
          line(column + (target - column) * start, center + 9 * start,
            column + (target - column) * end, center + 9 * end, neutral);
        }
      }
    }
    if (column >= 0 && column <= width) {
      const chosen = row.id === selected;
      circle([column, center], chosen ? 7 : 4.5, color(row.lane));
      if (chosen) circle([column, center], 3.1, surface);
      nodes.push({ row: index, x: column, y: center, radius: 9 });
    }
    incoming = [...row.through, ...row.parents.flatMap((parent) => parent.lane ? [parent.lane] : [])];
    previousIndex = index;
  }
  return { triangles, nodes };
}

export function hitNode(nodes: GraphNode[], x: number, y: number) {
  return nodes.find((node) => Math.hypot(x - node.x, y - node.y) <= node.radius)?.row;
}