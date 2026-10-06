import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { setTimeout as delay } from 'node:timers/promises';

const base = 'http://127.0.0.1:7040';
async function request(method, path, body) {
  const response = await fetch(base + path, {
    method, headers: { 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
    signal: AbortSignal.timeout(45000),
  });
  const result = await response.json();
  if (!response.ok) throw new Error(JSON.stringify(result));
  return result.value;
}
async function script(session, source) {
  return request('POST', `/session/${session}/execute/sync`, { script: source, args: [] });
}
async function screenshot(session, path) {
  const data = await request('GET', `/session/${session}/screenshot`);
  writeFileSync(path, Buffer.from(data, 'base64'));
}

const mode = process.argv[2];
const label = process.argv[3] ?? 'default';
if (!['fixture', 'wala', 'diagnostics'].includes(mode) || !/^[a-z0-9-]+$/.test(label)) {
  throw new Error('Usage: node scripts/servo-smoke.mjs fixture|wala|diagnostics [label]');
}
mkdirSync('artifacts', { recursive: true });
if (mode === 'fixture') {
  const result = await request('POST', '/session', { capabilities: { alwaysMatch: { browserName: 'servo', acceptInsecureCerts: false } } });
  const session = result.sessionId;
  writeFileSync(`artifacts/servo-${label}-session.json`, JSON.stringify(result, null, 2));
  await request('POST', `/session/${session}/url`, { url: 'https://example.com/' });
  const ordinary = await script(session, 'return {url:location.href,title:document.title,text:document.body.innerText,wasm:typeof WebAssembly,userAgent:navigator.userAgent};');
  writeFileSync(`artifacts/servo-${label}-https.json`, JSON.stringify(ordinary, null, 2));
  await screenshot(session, `artifacts/servo-${label}-https.png`);
  await request('POST', `/session/${session}/url`, { url: 'http://127.0.0.1:8178/' });
  const element = await request('POST', `/session/${session}/element`, { using: 'css selector', value: '#run' });
  await request('POST', `/session/${session}/element/${element['element-6066-11e4-a52e-4f735466cecf']}/click`, {});
  let report;
  for (let attempt = 0; attempt < 40; attempt++) {
    const text = await script(session, 'return document.getElementById("report").textContent;');
    try { report = JSON.parse(text); } catch { report = undefined; }
    if (report && Object.keys(report.checks).length === 5 && Object.values(report.checks).every(c => c.status !== 'running')) break;
    await delay(1000);
  }
  writeFileSync(`artifacts/servo-${label}-fixture.json`, JSON.stringify(report ?? { error: 'Fixture did not finish' }, null, 2));
  await screenshot(session, `artifacts/servo-${label}-fixture.png`);
  console.log(JSON.stringify({ ordinary, report }, null, 2));
} else if (mode === 'wala') {
  const { sessionId: session } = JSON.parse(readFileSync(`artifacts/servo-${label}-session.json`, 'utf8'));
  await request('POST', `/session/${session}/url`, { url: 'https://not-real.games/wala/' });
  await delay(12000);
  const report = await script(session, 'return {url:location.href,title:document.title,text:document.body.innerText,canvases:Array.from(document.querySelectorAll("canvas")).map(c=>({width:c.width,height:c.height})),gpu:typeof navigator.gpu,wasm:typeof WebAssembly,readyState:document.readyState,resources:performance.getEntriesByType("resource").map(r=>({name:r.name,duration:r.duration,transferSize:r.transferSize}))};');
  writeFileSync(`artifacts/servo-${label}-wala.json`, JSON.stringify(report, null, 2));
  await screenshot(session, `artifacts/servo-${label}-wala.png`);
  console.log(JSON.stringify(report, null, 2));
} else if (mode === 'diagnostics') {
  const { sessionId: session } = JSON.parse(readFileSync(`artifacts/servo-${label}-session.json`, 'utf8'));
  await request('POST', `/session/${session}/window/rect`, { width: 1200, height: 900 });
  await delay(2000);
  const resized = await script(session, 'return {viewport:[innerWidth,innerHeight],canvases:Array.from(document.querySelectorAll("canvas")).map(c=>({width:c.width,height:c.height}))};');
  writeFileSync(`artifacts/servo-${label}-wala-resize.json`, JSON.stringify(resized, null, 2));
  await screenshot(session, `artifacts/servo-${label}-wala-resize.png`);
  await request('POST', `/session/${session}/url`, { url: 'https://not-real.games/wala/?diagnostics=1' });
  let diagnostics;
  for (let attempt = 0; attempt < 45; attempt++) {
    const text = await script(session, 'return document.getElementById("diagnostics")?.textContent ?? null;');
    try { diagnostics = JSON.parse(text); } catch { diagnostics = undefined; }
    if (diagnostics && !diagnostics.running) break;
    await delay(1000);
  }
  writeFileSync(`artifacts/servo-${label}-wala-diagnostics.json`, JSON.stringify(diagnostics ?? { error: 'Diagnostics did not finish' }, null, 2));
  await screenshot(session, `artifacts/servo-${label}-wala-diagnostics.png`);
  console.log(JSON.stringify({resized,diagnostics}, null, 2));
}
