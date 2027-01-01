// Fetches the part of the program that isn't needed in the first moment (app/src/later.rs, dev/web.mjs) and joins it
// to the one that runs: both use the same memory and the same table of functions.
import { initSync } from './purrlor.js';

/** `tell` is a function of the program's, by its place in the table. It hears whether the part is there now. */
export async function later(tell, about) {
  const main = initSync();
  let there = false;
  for (let wait = 1000; ; wait = Math.min(wait * 2, 15000)) {
    let answer;
    try {
      answer = await fetch(new URL('later.wasm', import.meta.url));
    } catch {
      // No connection. It is fetched once there is one.
      await new Promise((done) => setTimeout(done, wait));
      continue;
    }
    try {
      if (!answer.ok) throw new Error(`later.wasm: ${answer.status}`);
      await WebAssembly.instantiateStreaming(answer, { env: { memory: main.memory }, __wasm_split: main });
      there = true;
    } catch (error) {
      console.error(error);
    }
    break;
  }
  main.__indirect_function_table.get(tell)(about, there);
}
