export function run() {
  const values = [1, 2, 3, 4, 5, 6, 7, 8];
  let round = 0;
  while (round < 1000) {
    let i = 0;
    while (i < values.length) {
      values[i] = values[i] + 1;
      i = i + 1;
    }
    round = round + 1;
  }
  let total = 0;
  let index = 0;
  while (index < values.length) {
    total = total + values[index];
    index = index + 1;
  }
  return total;
}
