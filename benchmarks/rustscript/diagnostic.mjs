// Arithmetic comparison only. This JavaScript function is not a native bridge.
function probeAdd(left, right) { return (left + right) | 0; }
export function run() {
  let total = 0;
  let i = 0;
  while (i < 5000) {
    total = total + probeAdd(i, 1);
    i = i + 1;
  }
  return total;
}
