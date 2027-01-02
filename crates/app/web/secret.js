// Files in DMs. The page encrypts them before they leave and opens them again, so the server only ever holds bytes
// it can't read. It can't clean them either, so what a camera wrote about where and with what is taken out here,
// as the server does it for other files (server/src/media/picture.rs and video.rs).
// Loaded when someone first needs it. An encrypted file is a 1, twelve random bytes and then AES-GCM's output.
window.purrlorSecret = (() => {
  const text = (bytes, from, length) => String.fromCharCode(...bytes.subarray(from, from + length));
  const starts = (bytes, from, what) => text(bytes, from, what.length) === what;
  const number = (bytes, at) => new DataView(bytes.buffer, bytes.byteOffset).getUint32(at);

  /** What it is, by how it starts. A name can say anything. */
  function kindOf(bytes, said) {
    if (starts(bytes, 0, '\x89PNG\r\n\x1a\n')) return 'image/png';
    if (starts(bytes, 0, '\xff\xd8\xff')) return 'image/jpeg';
    if (starts(bytes, 0, 'GIF8')) return 'image/gif';
    if (starts(bytes, 0, 'RIFF') && starts(bytes, 8, 'WEBP')) return 'image/webp';
    if (starts(bytes, 4, 'ftyp')) {
      const brand = text(bytes, 8, 4);
      if (/^(hei|hev|mif1|msf1|avi[fs])/.test(brand)) return 'application/octet-stream';
      return /^M4[AB] /.test(brand) ? 'audio/mp4' : brand === 'qt  ' ? 'video/quicktime' : 'video/mp4';
    }
    return /^(video\/(webm|ogg)|audio\/(mpeg|ogg|wav|flac|webm))$/.test(said) ? said : 'application/octet-stream';
  }

  /** Which way up it is, from a TIFF header as cameras write it. */
  function turned(tiff) {
    if (tiff.length < 8) return 1;
    const view = new DataView(tiff.buffer, tiff.byteOffset, tiff.length);
    const small = starts(tiff, 0, 'II');
    const list = view.getUint32(4, small);
    if (list + 2 > tiff.length) return 1;
    const count = view.getUint16(list, small);
    for (let at = list + 2; at + 12 <= Math.min(tiff.length, list + 2 + count * 12); at += 12) if (view.getUint16(at, small) === 0x112) return view.getUint16(at + 8, small);
    return 1;
  }

  /** Keeps what decoding needs, and colour. Nothing after the end stays, where phones hide more. */
  function cleanJpeg(bytes) {
    const kept = [bytes.subarray(0, 2)];
    let [at, turn] = [2, 1];
    for (;;) {
      if (bytes[at] !== 0xff) throw new Error('not a JPEG');
      const marker = bytes[at + 1];
      if (marker === undefined) throw new Error('cut off');
      if (marker === 0xff) {
        at += 1;
        continue;
      }
      if (marker === 0xd9) break;
      if (marker === 1 || (marker >= 0xd0 && marker <= 0xd7)) {
        kept.push(bytes.subarray(at, (at += 2)));
        continue;
      }
      const length = 2 + (bytes[at + 2] << 8) + bytes[at + 3];
      if (!(length >= 4) || at + length > bytes.length) throw new Error('cut off');
      if (marker === 0xe1 && starts(bytes, at + 4, 'Exif\0\0')) turn = turned(bytes.subarray(at + 10, at + length));
      const app = (marker >= 0xe0 && marker <= 0xef) || marker === 0xfe;
      const colour = (marker === 0xe0 && starts(bytes, at + 4, 'JFIF\0')) || (marker === 0xee && starts(bytes, at + 4, 'Adobe')) || (marker === 0xe2 && starts(bytes, at + 4, 'ICC_PROFILE\0'));
      if (!app || colour) kept.push(bytes.subarray(at, at + length));
      at += length;
      if (marker !== 0xda) continue;
      // The pixels, up to the next marker that isn't part of them.
      const from = at;
      while (at < bytes.length && !(bytes[at] === 0xff && bytes[at + 1] !== 0 && bytes[at + 1] !== 0xff && !(bytes[at + 1] >= 0xd0 && bytes[at + 1] <= 0xd7))) at += 1;
      kept.push(bytes.subarray(from, at));
    }
    kept.push(Uint8Array.of(0xff, 0xd9));
    return { kept, turn };
  }

  const PNG = new Set(['IHDR', 'PLTE', 'IDAT', 'IEND', 'tRNS', 'gAMA', 'cHRM', 'sRGB', 'iCCP', 'sBIT', 'bKGD', 'pHYs', 'cICP', 'acTL', 'fcTL', 'fdAT']);
  function cleanPng(bytes) {
    const kept = [bytes.subarray(0, 8)];
    let [at, turn, moving] = [8, 1, false];
    for (;;) {
      if (at + 12 > bytes.length) throw new Error('cut off');
      const [length, kind] = [12 + number(bytes, at), text(bytes, at + 4, 4)];
      if (at + length > bytes.length) throw new Error('cut off');
      if (kind === 'eXIf') turn = turned(bytes.subarray(at + 8, at + length - 4));
      moving ||= kind === 'acTL';
      if (PNG.has(kind)) kept.push(bytes.subarray(at, at + length));
      at += length;
      if (kind === 'IEND') return { kept, turn, moving };
    }
  }

  function cleanWebp(bytes) {
    const kept = [bytes.slice(0, 12)];
    let [at, turn, moving, size] = [12, 1, false, 4];
    while (at + 8 <= bytes.length) {
      const kind = text(bytes, at, 4);
      const inside = new DataView(bytes.buffer, bytes.byteOffset).getUint32(at + 4, true);
      const length = 8 + inside + (inside & 1);
      if (at + 8 + inside > bytes.length) throw new Error('cut off');
      const part = bytes.slice(at, at + length);
      if (kind === 'EXIF') turn = turned(part.subarray(starts(part, 8, 'Exif\0\0') ? 14 : 8));
      moving ||= kind === 'ANIM';
      // Whether there is EXIF, and XMP.
      if (kind === 'VP8X') part[8] &= ~0b1100;
      if (['VP8X', 'VP8 ', 'VP8L', 'ALPH', 'ANIM', 'ANMF', 'ICCP'].includes(kind)) {
        kept.push(part);
        size += part.length;
      }
      at += length;
    }
    new DataView(kept[0].buffer).setUint32(4, size, true);
    return { kept, turn, moving };
  }

  /** Blanks what an MP4 or QuickTime file says about itself. Its length stays, so everything in it is still where
   *  the file says it is. */
  function cleanVideo(bytes, from = 0, to = bytes.length) {
    const view = new DataView(bytes.buffer, bytes.byteOffset);
    for (let at = from; at + 8 <= to; ) {
      let [length, head] = [view.getUint32(at), 8];
      const kind = text(bytes, at + 4, 4);
      if (length === 1 && at + 16 <= to) [length, head] = [Number(view.getBigUint64(at + 8)), 16];
      else if (length === 0) length = to - at;
      if (length < head || at + length > to) throw new Error('not whole');
      if (['udta', 'meta', 'uuid'].includes(kind)) {
        bytes.set([0x66, 0x72, 0x65, 0x65], at + 4);
        bytes.fill(0, at + head, at + length);
      } else if (['moov', 'trak', 'mdia'].includes(kind)) cleanVideo(bytes, at + head, at + length);
      at += length;
    }
  }

  const CLEAN = { 'image/png': cleanPng, 'image/jpeg': cleanJpeg, 'image/webp': cleanWebp };
  /** The file without what it needn't say, and its shape if it is a picture. Throws for a picture that is broken. */
  async function clean(bytes, kind) {
    if (/^(video\/(mp4|quicktime)|audio\/mp4)$/.test(kind)) cleanVideo(bytes);
    if (!kind.startsWith('image/')) return { blob: new Blob([bytes], { type: kind }) };
    const { kept, turn, moving } = CLEAN[kind]?.(bytes) ?? { kept: [bytes], turn: 1 };
    let blob = new Blob(kept, { type: kind });
    // Turned by the browser, since what said how it has to be is gone.
    const picture = await createImageBitmap(turn > 1 && !moving ? new Blob([bytes], { type: kind }) : blob);
    const { width, height } = picture;
    if (turn > 1 && !moving) {
      const canvas = Object.assign(document.createElement('canvas'), { width, height });
      canvas.getContext('2d').drawImage(picture, 0, 0);
      blob = await new Promise((yes, no) => canvas.toBlob((made) => (made ? yes(made) : no(new Error('not drawn'))), kind, 0.93));
      kind = blob.type;
    }
    picture.close();
    return { blob, kind, width, height };
  }

  /** Encrypts a file. The answer is what to send, and what opens it: that goes into the message itself. */
  async function close(file) {
    const bytes = new Uint8Array(await file.arrayBuffer());
    const kind = kindOf(bytes, file.type);
    const cleaned = await clean(bytes, kind);
    const [key, nonce] = [crypto.getRandomValues(new Uint8Array(32)), crypto.getRandomValues(new Uint8Array(12))];
    const lock = await crypto.subtle.importKey('raw', key, 'AES-GCM', false, ['encrypt']);
    const body = await crypto.subtle.encrypt({ name: 'AES-GCM', iv: nonce }, lock, await cleaned.blob.arrayBuffer());
    const blob = new Blob([Uint8Array.of(1), nonce, body]);
    return { blob, about: { kind, ...cleaned, blob: undefined, size: cleaned.blob.size, sealed: blob.size, key: [...key] } };
  }

  /** Fetches one and opens it. Throws if it isn't what the message said. */
  async function open(url, key, kind) {
    const answer = await fetch(url);
    if (!answer.ok) throw new Error(`the server answered ${answer.status}`);
    const bytes = new Uint8Array(await answer.arrayBuffer());
    if (bytes[0] !== 1) throw new Error('of another kind');
    const lock = await crypto.subtle.importKey('raw', Uint8Array.from(key), 'AES-GCM', false, ['decrypt']);
    const body = await crypto.subtle.decrypt({ name: 'AES-GCM', iv: bytes.subarray(1, 13) }, lock, bytes.subarray(13));
    return new Blob([body], { type: kind });
  }

  /** One thing in a ZIP file: what it says of it, and the thing. */
  async function part(name, blob) {
    table ??= Uint32Array.from({ length: 256 }, (_, at) => {
      for (let bit = 0; bit < 8; bit++) at = at & 1 ? (at >>> 1) ^ 0xedb88320 : at >>> 1;
      return at >>> 0;
    });
    let sum = ~0;
    for (const byte of new Uint8Array(await blob.arrayBuffer())) sum = (sum >>> 8) ^ table[(sum ^ byte) & 255];
    const called = new TextEncoder().encode(name);
    const about = new DataView(new ArrayBuffer(26));
    // Made for 2.0, named in UTF-8, as it is, and from 1980: when it was sent is in the text.
    for (const [at, value] of [[0, 20], [2, 0x800], [8, 33], [22, called.length]]) about.setUint16(at, value, true);
    for (const [at, value] of [[10, ~sum >>> 0], [14, blob.size], [18, blob.size]]) about.setUint32(at, value, true);
    return { about, called, blob };
  }
  let table = null;
  /** A ZIP file of such parts. */
  function zip(parts) {
    const [body, list] = [[], []];
    let [at, size] = [0, 0];
    const word = (number) => new Uint32Array([number]);
    for (const { about, called, blob } of parts) {
      body.push('PK\x03\x04', about, called, blob);
      list.push('PK\x01\x02\x14\0', about, new Uint8Array(10), word(at), called);
      at += 30 + called.length + blob.size;
      size += 46 + called.length;
    }
    const count = new Uint16Array([0, 0, parts.length, parts.length]);
    return new Blob([...body, ...list, 'PK\x05\x06', count, word(size), word(at), new Uint8Array(2)], { type: 'application/zip' });
  }
  return { close, open, part, zip };
})();
