const wait = (ms) => new Promise((done) => setTimeout(done, ms));
const frame = () => new Promise((done) => requestAnimationFrame(done));
const box = () => document.querySelector('.scroller');
while (!box() || !document.querySelector('.row')) await wait(50);
await wait(1500);
const start = performance.now();

// Scrolls up at a steady speed for a while; notes each frame's length, and whether the view had
// rows across it or blank space, and whether a message on screen moved by itself between scroll steps.
async function scroll(pixelsPerSecond, seconds) {
  const el = box();
  const rect = el.getBoundingClientRect();
  const spots = [0.05, 0.5, 0.95].map((part) => rect.top + rect.height * part);
  const frames = [];
  let blank = 0;
  let jumps = 0;
  let held = null;
  let heldTop = 0;
  let last = await frame();
  const end = last + seconds * 1000;
  while (last < end) {
    const now = await frame();
    frames.push(now - last);
    if (held?.isConnected && Math.abs(held.getBoundingClientRect().top - heldTop) > 1.5) jumps += 1;
    el.scrollTop -= (pixelsPerSecond * (now - last)) / 1000;
    if (spots.some((y) => !document.elementFromPoint(rect.left + 200, y)?.closest('.row'))) blank += 1;
    held = document.elementFromPoint(rect.left + 200, spots[1])?.closest('.row');
    heldTop = held?.getBoundingClientRect().top;
    last = now;
  }
  frames.sort((a, b) => a - b);
  const total = frames.reduce((a, b) => a + b, 0);
  const at = (p) => Math.round(frames[Math.min(frames.length - 1, Math.floor(frames.length * p))] * 10) / 10;
  return {
    fps: Math.round((frames.length / total) * 10000) / 10,
    over20msPercent: Math.round((frames.filter((f) => f > 20).length / frames.length) * 10000) / 100,
    p50: at(0.5), p95: at(0.95), p99: at(0.99), worst: at(1),
    jumps,
    blankPercent: Math.round((blank / frames.length) * 10000) / 100,
    rowsInPage: document.querySelectorAll('.row').length,
  };
}
const reading = await scroll(1500, 8);
const flick = await scroll(12000, 8);

const switches = [];
for (let i = 0; i < 20; i += 1) {
  const buttons = document.querySelectorAll('.channel');
  const target = buttons[1 + (i % 2)];
  const before = box();
  const from = performance.now();
  target.click();
  while (box() === before || !document.querySelector('.row')) await frame();
  await frame();
  switches.push(Math.round(performance.now() - from));
  await wait(120);
}
switches.sort((a, b) => a - b);
const result = {
  agent: navigator.userAgent, reading, flick,
  switchMs: { median: switches[10], worst: switches[19] },
  webrtc: typeof RTCPeerConnection !== 'undefined',
  seconds: Math.round((performance.now() - start) / 1000),
};
window.proofResult = result;
return result;
