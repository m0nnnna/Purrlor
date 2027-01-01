// Builds the web app into a folder for the server (PURRLOR_WEB):
//
//   node crates/dev/web.mjs [--quick] [folder]     (crates/target/web unless you say another)
//
// --quick is for working on it: built sooner, and larger.
//
// Needs wasm-bindgen and wasm-split-cli in the versions that Cargo.lock has: `sh crates/dev/web-tools.sh`. The second cuts
// what nobody needs in the first moment (app/src/later.rs) into a file of its own.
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

// For the cut below, what calls what stays written in it, and no text shares its bytes with another that ends the same
// (-O0 is the linker's): the cut would wipe them from one part for not being used there.
run('cargo', 'rustc', '-p', 'purrlor-app', '--features', 'web', '--profile', profile, '--target', 'wasm32-unknown-unknown', '--locked', '--', '-Clink-arg=--emit-relocs', '-Clink-arg=-O0');
rmSync(made, { recursive: true, force: true });
const built = join(crates, `target/wasm32-unknown-unknown/${profile}/purrlor-app.wasm`);
run('wasm-bindgen', '--target', 'web', '--no-typescript', '--no-demangle', '--keep-lld-exports', '--out-dir', made, '--out-name', 'purrlor', built);

// The cut. It goes by the names of functions, which nobody needs afterwards.
const cut = join(crates, 'target/web-cut');
apart(readFileSync(built));
run('wasm-split-cli', 'split', built, join(made, 'purrlor_bg.wasm'), cut);
const parts = readdirSync(cut).filter((file) => /^module_.*\.wasm$/.test(file));
const load = readFileSync(join(cut, '__wasm_split.js'), 'utf8').match(/__wasm_split_load_later_\w+/g);
if (parts.length !== 1 || load?.length !== 1) throw new Error(`expected one part to fetch later, got ${parts.join(', ')}`);
writeFileSync(join(made, 'purrlor_bg.wasm'), nameless(readFileSync(join(cut, 'main.wasm'))));
writeFileSync(join(made, 'later.wasm'), nameless(readFileSync(join(cut, parts[0]))));
writeFileSync(join(made, '__wasm_split.js'), `export { later as ${load[0]} } from './later.js';\n`);

/** A program's sections: their kinds, the names of the custom ones, and where each and what is in it begins and ends. */
function* sections(program) {
  const read = reader(program, 8);
  while (read.at < program.length) {
    const from = read.at;
    const kind = program[read.at++];
    const end = read.number() + read.at;
    yield { kind, name: kind === 0 ? read.text() : '', from, at: read.at, end };
    read.at = end;
  }
}

function reader(program, at) {
  return {
    at,
    number() {
      let [all, by] = [0, 1];
      for (;; by *= 128) {
        const byte = program[this.at++];
        all += (byte & 127) * by;
        if (byte < 128) return all;
      }
    },
    text() {
      const length = this.number();
      return program.toString('utf8', this.at, (this.at += length));
    },
  };
}

/** The program without the section that holds its functions' names. */
function nameless(program) {
  return Buffer.concat([program.subarray(0, 8), ...[...sections(program)].filter(({ name }) => name !== 'name').map(({ from, end }) => program.subarray(from, end))]);
}

/** Makes sure that no two pieces of data share bytes. */
function apart(program) {
  const linking = [...sections(program)].find(({ name }) => name === 'linking');
  const read = reader(program, linking.at);
  read.number();
  const pieces = [];
  while (read.at < linking.end) {
    const kind = program[read.at++];
    const end = read.number() + read.at;
    if (kind === 8) {
      for (let left = read.number(); left > 0; left--) {
        const what = program[read.at++];
        const flags = read.number();
        const elsewhere = flags & 0x10;
        if (what === 1) {
          read.text();
          if (!elsewhere) pieces.push([read.number(), read.number(), read.number()]);
        } else {
          read.number();
          if (what !== 3 && (!elsewhere || flags & 0x40)) read.text();
        }
      }
    }
    read.at = end;
  }
  const there = pieces.filter(([, , size]) => size).sort((a, b) => a[0] - b[0] || a[1] - b[1]);
  const shared = there.filter(([segment, from], at) => at && there[at - 1][0] === segment && there[at - 1][1] + there[at - 1][2] > from);
  if (!there.length || shared.length) throw new Error(`${shared.length} of ${there.length} pieces of data share bytes with another: the program can't be cut in two`);
}

const files = (folder) => readdirSync(folder, { recursive: true, withFileTypes: true }).filter((file) => file.isFile()).map((file) => join(file.parentPath, file.name)).sort();
const name = (...paths) => {
  const hash = createHash('sha256');
  for (const path of paths) hash.update(readFileSync(path));
  return hash.digest('hex').slice(0, 12);
};

const fonts = name(...files(join(from, 'fonts')));
writeFileSync(join(made, 'app.css'), readFileSync(join(from, 'app.css'), 'utf8').replaceAll('url("fonts/', `url("../${fonts}/`));
for (const file of ['page.js', 'start.js', 'later.js', 'call.js', 'secret.js', 'emoji.js', 'sounds.js', 'livekit/livekit-client.umd.js', 'live.js', 'together.js', 'themes.js', 'tour.js', 'hls/hls.min.js']) copyFileSync(join(from, file), join(made, basename(file).replace('.umd', '')));
const code = name(...files(made));

rmSync(join(to, 'app'), { recursive: true, force: true });
mkdirSync(join(to, 'app'), { recursive: true });
cpSync(made, join(to, 'app', code), { recursive: true });
cpSync(join(from, 'fonts'), join(to, 'app', fonts), { recursive: true });
cpSync(join(from, 'tour'), join(to, 'tour'), { recursive: true });
for (const file of readdirSync(from).filter((file) => /\.(png|webmanifest)$/.test(file) || file === 'sw.js')) copyFileSync(join(from, file), join(to, file));
writeFileSync(join(to, 'index.html'), readFileSync(join(from, 'index.html'), 'utf8').replaceAll('{app}', `/app/${code}`));

let [sent, calls, later, streams, rest] = [0, 0, 0, 0, 0];
for (const file of files(to).filter((file) => /\.(html|css|js|wasm|webmanifest)$/.test(file))) {
  const small = brotliCompressSync(readFileSync(file), { params: { [constants.BROTLI_PARAM_QUALITY]: quick ? 4 : 11, [constants.BROTLI_PARAM_LGWIN]: 24 } });
  writeFileSync(`${file}.br`, small);
  if (/later\.wasm$/.test(file)) rest = small.length;
  else if (/(call|together)\.js$|livekit/.test(file)) calls += small.length;
  else if (/tour\.js$/.test(file)) continue;
  else if (/secret\.js$/.test(file)) later += small.length;
  else if (/(live|hls\.min)\.js$/.test(file)) streams += small.length;
  else sent += small.length;
  if (file.endsWith('.wasm')) console.log(`${basename(file)}: ${Math.round(statSync(file).size / 1024)} KB, sent as ${Math.round(small.length / 1024)} KB`);
}
console.log(`${to}: ${Math.round(sent / 1024)} KB to send, fonts apart, ${Math.round(rest / 1024)} KB once it is there, and ${Math.round(calls / 1024)} KB more to join a call, ${Math.round(streams / 1024)} KB for live streams, ${(later / 1024).toFixed(1)} KB for files in DMs`);
