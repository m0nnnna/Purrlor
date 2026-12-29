// What only a page can do. The browser loads this file before the app, and the desktop app puts it in its page.
// Rust calls these by name, with elements by their id. See src/page.rs.
window.purrlor = (() => {
  const by = (id) => document.getElementById(id);

  // --- The message list ------------------------------------------------------------------------------------
  // Holds the page still while Rust adds and takes away messages above, and asks for more when an end is near.
  // Browsers with scroll anchoring do the first part themselves. WebKit has none, so there we do it.
  const NEAR = 1500;
  const anchors = CSS.supports('overflow-anchor', 'auto') && !/ownanchor/.test(location.search);
  const lists = new Map();

  function keep(id, tell) {
    const list = by(id);
    if (!list) return () => {};
    let [pinned, told, before, frame, waiting] = [true, null, 0, 0, false];
    let anchor = null;
    let offset = 0;
    if (!anchors) list.style.overflowAnchor = 'none';
    const last = () => list.dataset.last === 'true';
    const end = () => list.scrollHeight - list.clientHeight;
    const rows = () => list.querySelector('.rows').children;

    const pin = (now) => {
      pinned = now;
      if (told !== now) tell({ pinned: (told = now) });
    };
    /** Remembers the first row in view and where it is. */
    const remember = () => {
      if (anchors) return;
      const all = rows();
      const top = list.getBoundingClientRect().top;
      let [low, high] = [0, all.length - 1];
      while (low < high) {
        const middle = (low + high) >> 1;
        if (all[middle].getBoundingClientRect().bottom > top) high = middle;
        else low = middle + 1;
      }
      anchor = all[low] ?? null;
      offset = anchor ? anchor.getBoundingClientRect().top - top : 0;
    };
    const look = () => {
      frame = 0;
      if (waiting) return;
      const older = list.dataset.first !== 'true' && list.scrollTop < NEAR;
      const newer = !last() && end() - list.scrollTop < NEAR;
      if (older || newer) {
        waiting = true;
        tell({ more: older && (list.scrollTop < end() - list.scrollTop || !newer) ? 'older' : 'newer' });
      }
    };
    const soon = () => (frame ||= requestAnimationFrame(look));
    const settle = () => {
      // They may have scrolled since we last heard: that is theirs, and only the rest is ours to undo.
      const theirs = anchors ? 0 : before - list.scrollTop;
      if (pinned && theirs > 2 && end() - list.scrollTop > 2) pin(false);
      if (pinned) list.scrollTop = end();
      else if (!anchors && anchor?.isConnected) {
        const moved = anchor.getBoundingClientRect().top - list.getBoundingClientRect().top - offset - theirs;
        if (Math.abs(moved) > 0.5) list.scrollTop += moved;
      }
      before = list.scrollTop;
      remember();
      soon();
    };
    const scrolled = () => {
      const now = list.scrollTop;
      pin(last() && (now > end() - 2 || (pinned && now >= before)));
      before = now;
      remember();
      soon();
    };
    const changes = new MutationObserver(() => {
      waiting = false;
      settle();
    });
    const sizes = new ResizeObserver(settle);
    changes.observe(list, { childList: true, subtree: true, attributes: true, attributeFilter: ['data-first', 'data-last'] });
    sizes.observe(list);
    sizes.observe(list.querySelector('.rows'));
    list.addEventListener('scroll', scrolled, { passive: true });
    lists.set(id, {
      bottom: () => {
        pin(true);
        settle();
      },
      show: (row) => {
        pin(false);
        row.scrollIntoView({ block: 'center' });
        before = list.scrollTop;
        remember();
      },
    });
    settle();
    tell({ pinned: (told = true) });
    return () => {
      cancelAnimationFrame(frame);
      changes.disconnect();
      sizes.disconnect();
      list.removeEventListener('scroll', scrolled);
      lists.delete(id);
    };
  }

  /** To the newest message, once Rust has drawn it. */
  const bottom = (id) => requestAnimationFrame(() => lists.get(id)?.bottom());

  /** To one message, which may take a few frames to be there. */
  function show(id, message, tries = 30) {
    const row = by(message);
    if (row && lists.has(id)) {
      lists.get(id).show(row);
      row.classList.remove('found');
      void row.offsetWidth;
      row.classList.add('found');
    } else if (tries) requestAnimationFrame(() => show(id, message, tries - 1));
  }

  // --- Dialogs, focus and typing ---------------------------------------------------------------------------
  /** Opens a <dialog>, which keeps the focus inside it, and says when the person wants it closed. */
  function dialog(id, tell) {
    const box = by(id);
    if (!box) return () => {};
    const back = document.activeElement;
    const cancel = (event) => {
      event.preventDefault();
      tell({ close: true });
    };
    // Pressed and let go outside. Selecting text in a field and letting go outside doesn't close it.
    let outside = false;
    const down = (event) => (outside = event.target === box);
    const up = (event) => outside && event.target === box && tell({ close: true });
    box.addEventListener('cancel', cancel);
    box.addEventListener('pointerdown', down);
    box.addEventListener('click', up);
    box.showModal();
    box.querySelector('[data-focus]')?.focus();
    return () => {
      if (box.open) box.close();
      if (back?.isConnected) back.focus();
    };
  }

  const focus = (id) => requestAnimationFrame(() => {
    const field = by(id);
    if (!field || matchMedia('(hover: none)').matches) return;
    field.focus();
    field.setSelectionRange?.(field.value.length, field.value.length);
  });

  /** Makes a text field as high as its text. CSS limits how far. */
  function grow(id) {
    const field = by(id);
    if (!field) return;
    field.style.height = 'auto';
    field.style.height = `${field.scrollHeight}px`;
  }

  const put = (id, text) => {
    const field = by(id);
    if (field) field.value = text;
  };

  /** Puts something above every window that is open. */
  const raise = (id) => {
    const box = by(id);
    if (box?.matches(':popover-open')) box.hidePopover();
    box?.showPopover?.();
  };

  /** Puts text in a field. While someone types, the field's own text counts and Rust only listens: a slow
   *  answer must not undo a letter. */
  function fill(id, text) {
    const field = by(id);
    if (!field) return;
    field.value = text;
    grow(id);
    focus(id);
  }

  // --- Files ------------------------------------------------------------------------------------------------
  // The page holds the files and sends them: chosen, pasted or dropped. Rust is told about them and says where
  // each may go.
  const PART = 8 * 1024 * 1024;
  const picked = new Map();
  const choosers = new Map();
  let keys = 0;

  /** A video's size is for the page to find out: the server takes it as a claim and no more. */
  const measure = (file) => new Promise((yes) => {
    if (!file.type.startsWith('video/')) return yes({});
    const video = document.createElement('video');
    const url = URL.createObjectURL(file);
    const done = () => {
      clearTimeout(late);
      URL.revokeObjectURL(url);
      yes({ width: video.videoWidth || 0, height: video.videoHeight || 0 });
    };
    const late = setTimeout(done, 3000);
    video.preload = 'metadata';
    video.onloadedmetadata = video.onerror = done;
    video.src = url;
  });

  /** Takes files for an element: what is pasted into it or dropped on it, and what `pick` chooses. */
  function attach(id, tell) {
    const box = by(id);
    if (!box) return () => {};
    const own = new Set();
    const take = async (files) => {
      const add = [];
      for (const file of files) {
        const key = ++keys;
        picked.set(key, { file, tell });
        own.add(key);
        add.push({ key, name: file.name, size: file.size, type: file.type, ...(await measure(file)) });
      }
      if (add.length) tell({ add });
    };
    // Not in the page, so the desktop app leaves its clicks alone.
    const chooser = document.createElement('input');
    chooser.type = 'file';
    chooser.multiple = true;
    chooser.onchange = () => {
      take([...chooser.files]);
      chooser.value = '';
    };
    choosers.set(id, chooser);
    const paste = (event) => {
      const files = [...(event.clipboardData?.files ?? [])];
      // Text copied along with a picture of it, as from a document, is pasted as text.
      if (!files.length || event.clipboardData.getData('text/plain')) return;
      event.preventDefault();
      take(files);
    };
    const over = (event) => {
      if (!event.dataTransfer.types.includes('Files')) return;
      event.preventDefault();
      box.dataset.drop = 'true';
    };
    const leave = (event) => box.contains(event.relatedTarget) || delete box.dataset.drop;
    const drop = (event) => {
      delete box.dataset.drop;
      if (!event.dataTransfer.files.length) return;
      event.preventDefault();
      take([...event.dataTransfer.files]);
    };
    const on = [['paste', paste], ['dragover', over], ['dragleave', leave], ['drop', drop]];
    for (const [what, then] of on) box.addEventListener(what, then);
    return () => {
      on.forEach(([what, then]) => box.removeEventListener(what, then));
      own.forEach(unpick);
      if (choosers.get(id) === chooser) choosers.delete(id);
    };
  }

  // A chooser opens only from the click itself, which in the desktop app Rust hears too late. So a button says
  // what it picks for, and the page opens it.
  addEventListener('click', (event) => {
    const button = event.target.closest?.('[data-pick]');
    const chooser = button && choosers.get(button.dataset.pick);
    if (!chooser) return;
    chooser.multiple = !button.dataset.one;
    chooser.accept = button.dataset.accept ?? '';
    chooser.click();
  }, true);

  const unpick = (key) => {
    picked.get(key)?.sending?.abort();
    picked.delete(key);
  };

  const part = (item, url, key, at) => new Promise((yes) => {
    const request = (item.sending = new XMLHttpRequest());
    request.open('POST', `${url}&at=${at}`);
    request.upload.onprogress = (event) => picked.has(key) && item.tell({ key, sent: at + event.loaded });
    request.onload = () => {
      let body = null;
      try {
        body = JSON.parse(request.responseText);
      } catch {}
      yes({ status: request.status, body });
    };
    request.onerror = () => yes({ status: 0 });
    request.onabort = () => yes(null);
    request.send(item.file.slice(at, at + PART));
  });

  /** Sends a file in parts, going on from where the server is after a lost connection. */
  async function upload(key, url) {
    const item = picked.get(key);
    if (!item) return;
    let [at, failures] = [0, 0];
    while (picked.has(key)) {
      const answer = await part(item, url, key, at);
      if (!answer || !picked.has(key)) return;
      if (answer.status === 200 && answer.body?.media) {
        picked.delete(key);
        return item.tell({ key, done: answer.body });
      }
      const have = answer.status === 200 ? answer.body?.have : undefined;
      if (have > at) [at, failures] = [have, 0];
      else if ((have !== undefined || answer.status === 0 || answer.status === 409) && ++failures < 6) {
        at = have ?? at;
        await new Promise((yes) => setTimeout(yes, failures * 1000));
      } else return item.tell({ key, failed: answer.body?.code ?? (answer.status === 0 ? 'home_offline' : 'server_error') });
    }
  }

  // A file dropped beside the box must not take the page away.
  for (const what of ['dragover', 'drop']) addEventListener(what, (event) => event.dataTransfer?.types.includes('Files') && event.preventDefault());

  /** Writes into a field where the cursor is, and lets Rust hear it. With `over`, in place of that many characters
   *  before the cursor. */
  function insert(id, text, over = 0) {
    const field = by(id);
    if (!field) return;
    const end = field.selectionEnd ?? field.value.length;
    const start = over ? Math.max(0, end - over) : (field.selectionStart ?? end);
    field.setRangeText(text, start, end, 'end');
    field.dispatchEvent(new Event('input', { bubbles: true }));
    field.focus();
  }

  /** One video or sound at a time. */
  addEventListener('play', (event) => document.querySelectorAll('video, audio').forEach((other) => other !== event.target && other.pause()), true);

  // --- The page itself -------------------------------------------------------------------------------------
  /** Says when the page is looked at, when the network is back, where the back button went, and whether there
   *  is room for one pane or more. */
  function watch(_, tell) {
    const narrow = matchMedia('(max-width: 760px)');
    const wide = () => tell({ narrow: narrow.matches });
    const seen = () => tell({ looking: document.visibilityState === 'visible' && document.hasFocus() });
    const online = () => tell({ online: true });
    const moved = () => tell({ moved: location.pathname });
    const on = [[document, 'visibilitychange', seen], [window, 'focus', seen], [window, 'blur', seen], [window, 'pageshow', seen], [window, 'online', online], [window, 'popstate', moved], [narrow, 'change', wide]];
    for (const [where, what, then] of on) where.addEventListener(what, then);
    seen();
    wide();
    return () => on.forEach(([where, what, then]) => where.removeEventListener(what, then));
  }

  const go = (path, replace) => {
    if (location.pathname !== path) history[replace ? 'replaceState' : 'pushState'](null, '', path);
  };
  const title = (text) => (document.title = text);
  /** The colours, now and the next time before anything is drawn. */
  const look = (theme, accent) => {
    const root = document.documentElement;
    try {
      localStorage.setItem('look', JSON.stringify([theme, accent]));
    } catch {}
    root.dataset.theme = theme || (matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark');
    root.dataset.accent = accent || 'ice';
  };
  try {
    look(...(JSON.parse(localStorage.getItem('look')) ?? []));
  } catch {
    look();
  }
  const copy = (text) => navigator.clipboard?.writeText(text).then(() => true, () => false) ?? false;
  let unsent = false;
  const hold = (now) => (unsent = now);
  addEventListener('beforeunload', (event) => unsent && event.preventDefault());

  // --- For the browser only: requests, passkeys and the saved copy -----------------------------------------
  async function call(method, path, body) {
    try {
      const answer = await fetch(`/api/v1/${path}`, { method, headers: body ? { 'content-type': 'application/json' } : {}, body: body || undefined });
      return JSON.stringify({ status: answer.status, body: await answer.json().catch(() => null) });
    } catch {
      return JSON.stringify({ status: 0, body: null });
    }
  }

  /** Makes a passkey or signs in with one. Empty if the person changed their mind. */
  async function passkey(kind, options) {
    try {
      const parse = kind === 'create' ? 'parseCreationOptionsFromJSON' : 'parseRequestOptionsFromJSON';
      const made = await navigator.credentials[kind]({ publicKey: PublicKeyCredential[parse](JSON.parse(options)) });
      return JSON.stringify(made.toJSON());
    } catch (error) {
      console.info('no passkey:', error.name);
      return error.name === 'InvalidStateError' ? 'have' : '';
    }
  }
  const passkeys = () => !!window.PublicKeyCredential?.parseRequestOptionsFromJSON;

  // The app's database, in pieces, so that a change writes only the pieces it touched. All of one change is
  // written or none of it.
  const PIECES = 'pieces';
  let database;
  const done = (request) => new Promise((yes, no) => {
    request.onsuccess = () => yes(request.result);
    request.onerror = () => no(request.error);
  });
  const files = () => (database ??= new Promise((yes, no) => {
    const request = indexedDB.open('purrlor', 1);
    request.onupgradeneeded = () => request.result.createObjectStore(PIECES);
    request.onsuccess = () => yes(request.result);
    request.onerror = () => no(request.error);
  }));

  async function load() {
    try {
      const store = (await files()).transaction(PIECES).objectStore(PIECES);
      const [size, pieces] = await Promise.all([done(store.get('size')), done(store.getAll(IDBKeyRange.bound(0, 1e9)))]);
      const all = new Uint8Array(size ?? 0);
      let at = 0;
      for (const piece of pieces) {
        if (at + piece.byteLength > all.length) return new Uint8Array();
        all.set(new Uint8Array(piece), at);
        at += piece.byteLength;
      }
      return at === all.length ? all : new Uint8Array();
    } catch (error) {
      console.warn('the saved copy:', error);
      return new Uint8Array();
    }
  }

  async function save(size, numbers, pieces, count) {
    const change = (await files()).transaction(PIECES, 'readwrite', { durability: 'relaxed' });
    const store = change.objectStore(PIECES);
    numbers.forEach((number, at) => store.put(pieces[at].buffer, number));
    store.delete(IDBKeyRange.bound(count, 1e9));
    store.put(size, 'size');
    return new Promise((yes, no) => {
      change.oncomplete = () => yes(true);
      change.onabort = () => no(change.error);
    });
  }

  async function forget() {
    const change = (await files()).transaction(PIECES, 'readwrite');
    change.objectStore(PIECES).clear();
    await new Promise((yes) => (change.oncomplete = change.onabort = yes));
  }

  /** Only one tab writes the saved copy. True if it is this one; otherwise `tell` says when it becomes so. */
  function claim(_, tell) {
    const locks = navigator.locks;
    if (!locks) {
      tell({ mine: true });
      return () => {};
    }
    const mine = (waited) => () => {
      tell({ mine: true, waited });
      return new Promise(() => {});
    };
    locks.request('purrlor-copy', { ifAvailable: true }, (lock) => {
      if (lock) return mine(false)();
      tell({ mine: false });
      locks.request('purrlor-copy', mine(true));
    });
    return () => {};
  }

  // --- How Rust listens ------------------------------------------------------------------------------------
  const listeners = { keep, dialog, watch, claim, attach };
  const stops = new Map();
  let next = 0;
  /** Starts one of the above that go on telling. `tell` gets JSON text. The number is for `stop`. */
  function listen(what, about, tell) {
    const number = ++next;
    let live = true;
    const end = listeners[what](about, (news) => live && tell(JSON.stringify(news)));
    stops.set(number, () => {
      live = false;
      end();
    });
    return number;
  }
  function stop(number) {
    stops.get(number)?.();
    stops.delete(number);
  }

  return { listen, stop, unpick, upload, insert, bottom, show, focus, grow, fill, put, raise, go, title, look, copy, hold, call, passkey, passkeys, load, save, forget };
})();
