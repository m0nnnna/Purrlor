import start from './purrlor.js';

window.purrlor.early();
start({ module_or_path: new URL('purrlor_bg.wasm', import.meta.url) });
