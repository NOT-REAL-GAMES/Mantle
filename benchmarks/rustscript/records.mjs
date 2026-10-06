export function run() {
  const point = { x: 0, y: 1 };
  let i = 0;
  while (i < 20000) {
    point.x = point.x + point.y;
    i = i + 1;
  }
  return point.x;
}
