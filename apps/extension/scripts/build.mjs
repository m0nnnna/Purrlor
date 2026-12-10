// Bundles the extension into dist/: the service worker (ESM), the content script and the options
// page script (IIFE, one file each, no imports at runtime), plus manifest.json and options.html.
// Entries that don't exist yet are skipped.
import { build } from 'esbuild';
import { cpSync, existsSync, mkdirSync, rmSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const out = join(root, 'dist');
rmSync(out, { recursive: true, force: true });
mkdirSync(out, { recursive: true });

const common = { bundle: true, platform: 'browser', target: 'chrome120', logLevel: 'warning', legalComments: 'none' };
const entries = [
  ['src/worker.ts', 'worker.js', 'esm'],
  ['src/content.ts', 'content.js', 'iife'],
  ['src/options.ts', 'options.js', 'iife'],
];

await Promise.all(
  entries
    .filter(([src]) => existsSync(join(root, src)))
    .map(([src, file, format]) => build({ ...common, format, entryPoints: [join(root, src)], outfile: join(out, file) })),
);

cpSync(join(root, 'manifest.json'), join(out, 'manifest.json'));
if (existsSync(join(root, 'src/options.html'))) cpSync(join(root, 'src/options.html'), join(out, 'options.html'));
