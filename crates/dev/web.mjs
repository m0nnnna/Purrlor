// Builds the web app into a folder for the server (PURRLOR_WEB):
//
//   node crates/dev/web.mjs [--quick] [folder]     (crates/target/web unless you say another)
//
// --quick is for working on it: built sooner, and larger.
//
// Needs wasm-bindgen in the version that Cargo.lock has: `cargo install wasm-bindgen-cli --version ...`
// The code goes under a folder named after its contents, so browsers can keep it for good.
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { copyFileSync, cpSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { basename, join, resolve } from 'node:path';
import { brotliCompressSync, constants } from 'node:zlib';

const crates = join(import.meta.dirname, '..');
const from = join(crates, 'app/web');
const quick = process.argv[2] === '--quick';
const profile = quick ? 'web-quick' : 'web';
const to = resolve(process.argv[quick ? 3 : 2] ?? join(crates, 'target/web'));
const made = join(crates, 'target/web-parts');
// SQLite comes with everything switched on. The app's saved copy uses none of this, and it would be downloaded.
const unused = ['FTS5', 'RTREE', 'SESSION', 'PREUPDATE_HOOK', 'DBPAGE_VTAB', 'DBSTAT_VTAB', 'BYTECODE_VTAB', 'STMTVTAB', 'MATH_FUNCTIONS', 'OFFSET_SQL_FUNC', 'COLUMN_METADATA', 'UNLOCK_NOTIFY'];
const env = { ...process.env, SQLITE_WASM_RS_FLAGS: [...unused.map((name) => `-USQLITE_ENABLE_${name}`), '-DSQLITE_OMIT_JSON'].join(' ') };
const run = (program, ...args) => execFileSync(program, args, { cwd: crates, stdio: 'inherit', env });

run('cargo', 'build', '-p', 'purrlor-app', '--features', 'web', '--profile', profile, '--target', 'wasm32-unknown-unknown', '--locked');
rmSync(made, { recursive: true, force: true });
run('wasm-bindgen', '--target', 'web', '--no-typescript', '--out-dir', made, '--out-name', 'purrlor', join(crates, `target/wasm32-unknown-unknown/${profile}/purrlor-app.wasm`));

const files = (folder) => readdirSync(folder, { recursive: true, withFileTypes: true }).filter((file) => file.isFile()).map((file) => join(file.parentPath, file.name)).sort();
const name = (...paths) => {
  const hash = createHash('sha256');
  for (const path of paths) hash.update(readFileSync(path));
  return hash.digest('hex').slice(0, 12);
};

const fonts = name(...files(join(from, 'fonts')));
writeFileSync(join(made, 'app.css'), readFileSync(join(from, 'app.css'), 'utf8').replaceAll('url("fonts/', `url("../${fonts}/`));
for (const file of ['page.js', 'start.js', 'call.js', 'secret.js', 'emoji.js', 'sounds.js', 'livekit/livekit-client.umd.js', 'live.js', 'together.js', 'themes.js', 'tour.js', 'hls/hls.min.js']) copyFileSync(join(from, file), join(made, basename(file).replace('.umd', '')));
const code = name(...files(made));

rmSync(join(to, 'app'), { recursive: true, force: true });
mkdirSync(join(to, 'app'), { recursive: true });
cpSync(made, join(to, 'app', code), { recursive: true });
cpSync(join(from, 'fonts'), join(to, 'app', fonts), { recursive: true });
cpSync(join(from, 'tour'), join(to, 'tour'), { recursive: true });
for (const file of readdirSync(from).filter((file) => /\.(png|webmanifest)$/.test(file) || file === 'sw.js')) copyFileSync(join(from, file), join(to, file));
writeFileSync(join(to, 'index.html'), readFileSync(join(from, 'index.html'), 'utf8').replaceAll('{app}', `/app/${code}`));

let [sent, calls, later, streams] = [0, 0, 0, 0];
for (const file of files(to).filter((file) => /\.(html|css|js|wasm|webmanifest)$/.test(file))) {
  const small = brotliCompressSync(readFileSync(file), { params: { [constants.BROTLI_PARAM_QUALITY]: quick ? 4 : 11, [constants.BROTLI_PARAM_LGWIN]: 24 } });
  writeFileSync(`${file}.br`, small);
  if (/(call|together)\.js$|livekit/.test(file)) calls += small.length;
  else if (/tour\.js$/.test(file)) continue;
  else if (/secret\.js$/.test(file)) later += small.length;
  else if (/(live|hls\.min)\.js$/.test(file)) streams += small.length;
  else sent += small.length;
  if (file.endsWith('.wasm')) console.log(`the program: ${Math.round(statSync(file).size / 1024)} KB, sent as ${Math.round(small.length / 1024)} KB`);
}
console.log(`${to}: ${Math.round(sent / 1024)} KB to send, fonts apart, and ${Math.round(calls / 1024)} KB more to join a call, ${Math.round(streams / 1024)} KB for live streams, ${(later / 1024).toFixed(1)} KB for files in DMs`);
