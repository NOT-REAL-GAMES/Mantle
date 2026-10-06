export function run() {
  let total = 0;
  let i = 0;
  while (i < 2000) {
    const point = { x: i, y: i + 1 };
    const pair = [point.x, point.y];
    total = total + pair[0] + pair[1];
    i = i + 1;
  }
  return total;
}
