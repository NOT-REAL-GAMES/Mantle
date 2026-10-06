async function delayed(value) {
  await new Promise((resolve) => setTimeout(resolve, 1));
  return value;
}
export async function run() {
  let total = 0;
  let i = 0;
  while (i < 10) {
    const first = delayed(i * 2);
    const second = delayed(i * 2 + 1);
    total = total + await first + await second;
    i = i + 1;
  }
  return total;
}
