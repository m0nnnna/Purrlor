// What only a page can do. The browser loads this file before the app, and the desktop app puts it in its page.
// Rust calls these by name, with elements by their id. See src/page.rs.
window.purrlor = (() => {
  const by = (id) => document.getElementById(id);
  const from = document.currentScript?.src;

  // --- What goes wrong here, told to this server and nobody else: the error, the kind of page, and the version.
  // Nothing about whose it is. `purrlor errors` and Server admin show it, and anyone can turn it off in their
  // settings. The installed apps load this file without an address, and say nothing.
  const told = new Set();
  let panicked = false;
  const kind = (path) => path.split('/').map((part, at) => !part || (at === 1 && /^[a-z-]{1,20}$/.test(part)) || /^(posts|events|news|reports|search|following|live|files|health|features|people)$/.test(part) ? part : part.startsWith('@') ? ':name' : ':id').join('/');
  const noise = /^Script error|ResizeObserver loop|AbortError|aborted|Failed to fetch|NetworkError|Load failed|connection was lost|request failed|play\(\) request/i;
  function trouble(error) {
    try {
      const message = error?.message ? `${error.name}: ${error.message}` : String(error);
      const stack = String(error?.stack ?? '');
      if (!from || stored('reports') === 'off' || touring || told.size >= 10 || told.has(message) || noise.test(message) || /-extension:/.test(stack)) return;
      if (panicked && /unreachable/.test(message)) return;
      told.add(message);
      const body = JSON.stringify({ message: message.slice(0, 500), stack: stack.slice(0, 4000), where: kind(location.pathname), version: new URL(from).pathname.split('/').at(-2) });
      fetch('/api/v1/errors', { method: 'POST', headers: { 'content-type': 'application/json' }, body, keepalive: true, credentials: 'omit' }).catch(() => {});
    } catch {}
  }
  addEventListener('error', (event) => {
    if (event.filename && !event.filename.startsWith(location.origin)) return;
    if (event.error || event.message) trouble(event.error ?? event.message);
  });
  addEventListener('unhandledrejection', (event) => trouble(event.reason));
  // The app's own code says it here when it breaks, and then only "unreachable" as an error.
  const complain = console.error.bind(console);
  console.error = (...all) => {
    complain(...all);
    const text = String(all[0]);
    if (!text.includes('panicked at')) return;
    const [message, ...stack] = text.split(/\n\s*Stack:/);
    trouble({ name: 'Panic', message: message.replace(/\s+/g, ' ').trim(), stack: stack.join('\n') });
    panicked = true;
  };

  // React to changes, not the initial state of a post mounted during scrolling.
  const motion = matchMedia('(prefers-reduced-motion: no-preference)');
  function sparkle(element) {
    if (!motion.matches || document.hidden || element.hasAttribute('data-spark')) return;
    element.setAttribute('data-spark', '');
    setTimeout(() => element.removeAttribute('data-spark'), 850);
  }
  new MutationObserver((changes) => {
    for (const { target, oldValue } of changes) {
      if (oldValue === 'false' && target.matches(':is(.act.like, .reaction)[aria-pressed="true"]')) sparkle(target);
    }
  }).observe(document, { subtree: true, attributes: true, attributeOldValue: true, attributeFilter: ['aria-pressed'] });

  // A badge can stay mounted across many deliveries. Only celebrate increases.
  const unreadNumber = label => Number(label?.match(/(?:^|, )(\d+) (?:new|unread|mentions)/)?.[1] ?? 0);
  new MutationObserver(changes => {
    if (!motion.matches || document.hidden) return;
    for (const { target, oldValue, attributeName } of changes) {
      if (!target.matches('.rail .space, .channels .badge, .channels .channel')) continue;
      if (attributeName === 'data-unread' && target.hasAttribute('data-unread')) sparkle(target);
      if (attributeName === 'aria-label' && oldValue && unreadNumber(target.getAttribute('aria-label')) > unreadNumber(oldValue)) {
        sparkle(target.closest('.channel') || target);
      }
    }
  }).observe(document, { subtree: true, attributeFilter: ['data-unread', 'aria-label'], attributeOldValue: true });

  // Voice-stage decoration only. Keyed tiles can move when the layout changes.
  // Compare the finished grid with its previous occupants, ignoring screen shares.
  const voiceTimers = new WeakMap();
  function voiceNotice(grid, changes) {
    const stage = grid.parentElement;
    if (!stage?.isConnected || stage.querySelector('.joining') || document.hidden) return;
    const people = '.tile:not([data-screen])';
    const current = new Set(grid.querySelectorAll(people));
    const before = new Set(current);
    for (const change of changes.reverse()) {
      for (const node of change.addedNodes) before.delete(node);
      for (const node of change.removedNodes) if (node.matches?.(people)) before.add(node);
    }
    if (!before.size || !current.size) return;
    const arrivals = [...current].filter(tile => !before.has(tile));
    const departures = [...before].filter(tile => !current.has(tile));
    if (!arrivals.length && !departures.length) return;
    arrivals.forEach(sparkle);
    const describe = (tiles, verb) => {
      const name = tiles[0].querySelector('footer span:not([title])')?.textContent;
      return `${tiles.length === 1 ? name || 'Someone' : tiles.length} ${verb}`;
    };
    const labels = [];
    if (arrivals.length) labels.push(describe(arrivals, 'joined'));
    if (departures.length) labels.push(describe(departures, 'left'));
    if (voiceTimers.has(stage)) {
      clearTimeout(voiceTimers.get(stage));
      // Restart the entrance even for two arrivals in quick succession.
      for (const animation of stage.getAnimations()) {
        if (['voice-in', 'voice-out'].includes(animation.animationName)) animation.currentTime = 0;
      }
    }
    stage.dataset.voiceNotice = labels.join(' · ');
    stage.dataset.voiceEvent = arrivals.length ? 'join' : 'leave';
    voiceTimers.set(stage, setTimeout(() => {
      delete stage.dataset.voiceNotice;
      delete stage.dataset.voiceEvent;
      voiceTimers.delete(stage);
    }, 1900));
  }
  new MutationObserver(records => {
    let changes;
    for (const record of records) {
      if (!record.target.classList?.contains('tiles') || !record.target.isConnected) continue;
      changes ??= new Map();
      if (!changes.has(record.target)) changes.set(record.target, []);
      changes.get(record.target).push(record);
    }
    changes?.forEach((batch, grid) => voiceNotice(grid, batch));
  }).observe(document, { subtree: true, childList: true });

  // What only decorates holds still while something scrolls: nobody looks at it then, and on a slow phone each of them
  // costs the scrolling some frames.
  let resting = 0;
  document.addEventListener('scroll', () => {
    const shell = document.querySelector('.shell');
    if (!shell) return;
    if (!resting) shell.setAttribute('data-scrolling', '');
    clearTimeout(resting);
    resting = setTimeout(() => {
      resting = 0;
      document.querySelector('.shell')?.removeAttribute('data-scrolling');
    }, 250);
  }, { capture: true, passive: true });

  // --- The message list ------------------------------------------------------------------------------------
  /** Brings something a link is to onto the screen, once it is there. It may also be in a part that isn't shown. */
  function reach(spot, left = 40) {
    const found = [...document.querySelectorAll(`[data-spot="${spot}"]`)].find((one) => one.offsetParent);
    found?.scrollIntoView({ block: 'center' });
    // And once more when it has its place: the page may still change its shape, and pictures above it come.
    if (!found && left > 0) setTimeout(reach, 100, spot, left - 1);
    else if (left > -1) setTimeout(reach, 600, spot, -1);
  }

  // Holds the page still while Rust adds and takes away messages above, and asks for more when an end is near.
  // Browsers with scroll anchoring do the first part themselves. WebKit has none, so there we do it.
  const NEAR = 1500;
  /** Less than this is rounding, as we hear of scrolling: putting it right each time could stop a list that glides. */
  const ROUNDED = 2;
  const anchors = CSS.supports('overflow-anchor', 'auto') && !/ownanchor/.test(location.search);
  const lists = new Map();

  function keep(id, tell) {
    const list = by(id);
    if (!list) return () => {};
    const heading = list.closest('.chat')?.querySelector(':scope > header');
    if (heading && id.startsWith('list-')) sparkle(heading);
    let [pinned, told, before, frame, waiting] = [true, null, 0, 0, false];
    let wheeled = -Infinity;
    let anchor = null;
    let offset = 0;
    // The topmost row and where it was. At the very top no browser holds the page still: what comes there would
    // push everything down.
    let head = null;
    let headAt = 0;
    // The last row and where it was, while the newest is in view: it goes down when they scroll up, and not when
    // something above comes or goes.
    let foot = null;
    let footAt = 0;
    const low = (row) => row.getBoundingClientRect().top - list.getBoundingClientRect().top;
    const place = (row) => row.getBoundingClientRect().top - list.getBoundingClientRect().top + list.scrollTop;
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
    /** Puts that row back where it was, but for what they have scrolled since. */
    const restore = (theirs, least) => {
      if (!anchor?.isConnected) return;
      const moved = anchor.getBoundingClientRect().top - list.getBoundingClientRect().top - offset - theirs;
      if (Math.abs(moved) > least) list.scrollTop += moved;
    };
    const stand = () => {
      foot = pinned ? (list.querySelector('.rows').lastElementChild ?? null) : null;
      if (foot) footAt = low(foot);
    };
    const look = () => {
      frame = 0;
      if (waiting || !lists.has(id)) return;
      const older = list.dataset.first !== 'true' && list.scrollTop < NEAR;
      const newer = !last() && end() - list.scrollTop < NEAR;
      if (older || newer) {
        waiting = true;
        tell({ more: older && (list.scrollTop < end() - list.scrollTop || !newer) ? 'older' : 'newer' });
      }
    };
    // Once this frame is painted: new rows are made then, and the next frame only has to paint them.
    const soon = () => (frame ||= requestAnimationFrame(() => setTimeout(look)));
    // A long message opens and closes where it is, also at the very end. Closed from further down, its beginning comes
    // back into view: what they were reading is gone.
    let fold = null;
    const unfold = (event) => {
      const box = event.target.closest('.unfold')?.previousElementSibling;
      if (box) fold = { box, high: box.offsetHeight, top: place(box) - list.scrollTop, at: performance.now() };
    };
    const settle = () => {
      if (fold && (!fold.box.isConnected || performance.now() - fold.at > 2000)) fold = null;
      if (fold && fold.box.offsetHeight !== fold.high) {
        list.scrollTop = place(fold.box) - (fold.box.offsetHeight > fold.high ? fold.top : Math.max(fold.top, 8));
        fold = null;
        pin(last() && end() - list.scrollTop < 2);
        before = list.scrollTop;
        remember();
        return soon();
      }
      // They may have scrolled since we last heard: that is theirs, and only the rest is ours to undo.
      let theirs = before - list.scrollTop;
      // A browser that holds the page still moves it too.
      if (anchors) theirs = theirs > 2 && foot?.isConnected ? Math.min(theirs, low(foot) - footAt) : 0;
      // The row under the mouse changes with the first turn of the wheel, before we hear of the scrolling.
      const going = performance.now() - wheeled < 300;
      if (pinned && (theirs > 2 || going) && end() - list.scrollTop > 2) pin(false);
      // Not for a pixel, nor while they set off: that would stop a list that has just begun to glide.
      if (pinned) {
        if (!going && Math.abs(end() - list.scrollTop) > 1) list.scrollTop = end();
      } else if (!anchors) restore(theirs, 0.5);
      else if (head?.isConnected && list.scrollTop <= 0) {
        const moved = place(head) - headAt;
        if (moved > 0.5) list.scrollTop = moved;
      }
      head = rows()[0] ?? null;
      headAt = head ? place(head) : 0;
      before = list.scrollTop;
      stand();
      remember();
      soon();
    };
    // Where they are, once they have stopped: for when they come back to this channel.
    let stopped = 0;
    const leaving = () => {
      clearTimeout(stopped);
      if (pinned || !id.startsWith('list-')) return;
      stopped = setTimeout(() => {
        const top = list.getBoundingClientRect().top;
        const all = rows();
        let [from, to] = [0, all.length - 1];
        while (from < to) {
          const middle = (from + to) >> 1;
          if (all[middle].getBoundingClientRect().bottom > top) to = middle;
          else from = middle + 1;
        }
        const row = all[from]?.querySelector(':scope > .row');
        if (row && !pinned) tell({ left: row.id.slice(2), off: Math.round(low(row)) });
      }, 200);
    };
    const scrolled = () => {
      const now = list.scrollTop;
      pin(last() && (now > end() - 2 || (pinned && now >= before)));
      // Something above may have changed its size just before, which would count as the row's place from now on.
      if (!anchors && !pinned) restore(before - now, ROUNDED);
      before = list.scrollTop;
      stand();
      remember();
      soon();
      leaving();
    };
    const wheel = (event) => {
      if (event.deltaY < 0) wheeled = performance.now();
    };
    const key = (event) => {
      if (/^(PageUp|ArrowUp|Home)$/.test(event.key) || (event.key === ' ' && event.shiftKey)) wheeled = performance.now();
    };
    // Only animate appends at the live edge. Older pages and jumps replace or prepend rows.
    const stack = list.querySelector('.rows');
    let tail = stack.lastElementChild;
    let live = last();
    const changes = new MutationObserver((records) => {
      waiting = false;
      settle();
      const next = stack.lastElementChild;
      if (motion.matches) {
        if (live && last() && pinned && next !== tail) {
          const row = next?.querySelector(':scope > .row:not(.blocked, [data-failed])');
          const appended = tail?.parentNode === stack && tail.matches('.line, .start:has(h3)');
          if (row && (appended || row.hasAttribute('data-sending'))) sparkle(row);
        }
        // A first emoji creates a button already pressed, without a false → true change.
        for (const { target, addedNodes } of records) {
          if (!addedNodes.length || !target.matches('.row, .reactions')) continue;
          for (const node of addedNodes) {
            if (node.nodeType !== 1) continue;
            const pressed = '.reaction[aria-pressed="true"]';
            if (node.matches(pressed)) sparkle(node);
            if (node.matches('.reactions')) node.querySelectorAll(pressed).forEach(sparkle);
          }
        }
      }
      tail = next;
      live = last();
    });
    const sizes = new ResizeObserver(settle);
    changes.observe(list, { childList: true, subtree: true, attributes: true, attributeFilter: ['data-first', 'data-last'] });
    sizes.observe(list);
    sizes.observe(list.querySelector('.rows'));
    list.addEventListener('scroll', scrolled, { passive: true });
    list.addEventListener('wheel', wheel, { passive: true });
    list.addEventListener('keydown', key);
    // Before Rust hears of it.
    list.addEventListener('click', unfold, true);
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
    // Where they left it, if they were further up.
    const left = list.dataset.left && by(list.dataset.left);
    if (left) {
      pinned = false;
      list.scrollTop = place(left) - Number(list.dataset.off);
      pinned = last() && end() - list.scrollTop < 2;
    }
    settle();
    tell({ pinned: (told = pinned) });
    return () => {
      cancelAnimationFrame(frame);
      clearTimeout(stopped);
      changes.disconnect();
      sizes.disconnect();
      list.removeEventListener('scroll', scrolled);
      list.removeEventListener('wheel', wheel);
      list.removeEventListener('keydown', key);
      list.removeEventListener('click', unfold, true);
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

  // --- Feeds -------------------------------------------------------------------------------------------------
  // Only the posts near the screen are drawn. Each has a slot that is always there, which keeps the room it took.
  const heights = new Map();

  function feed(about, tell) {
    const { id, top, post } = JSON.parse(about);
    const list = by(id);
    if (!list) return () => {};
    let [slots, frame, anchor, offset] = [[], 0, null, 0];
    // A grid's places have their size from the styles.
    const sized = !list.classList.contains('grid-feed');
    // `drawn` is what Rust has been told is drawn, which the page may not show yet.
    const [show, hide, drawn] = [new Set(), new Set(), new WeakSet()];
    if (!anchors) list.style.overflowAnchor = 'none';
    const from = (slot) => slot.getBoundingClientRect().top - list.getBoundingClientRect().top;
    /** The first slot that isn't above the screen. */
    const first = () => {
      const edge = list.getBoundingClientRect().top;
      let [low, high] = [0, slots.length - 1];
      while (low < high) {
        const middle = (low + high) >> 1;
        if (slots[middle].getBoundingClientRect().bottom > edge) high = middle;
        else low = middle + 1;
      }
      return slots[low] ?? null;
    };
    /** What is held still where there is no scroll anchoring: the first slot that starts on the screen, since
     *  what is above it may still change its size. */
    let [held, heldAt, scrolledTo] = [null, 0, 0];
    const remember = () => {
      anchor = first();
      offset = anchor ? from(anchor) : 0;
      if (anchors) return;
      held = anchor && offset < 0 ? (slots[slots.indexOf(anchor) + 1] ?? anchor) : anchor;
      heldAt = held ? from(held) : 0;
      scrolledTo = list.scrollTop;
    };
    /** Puts back what moved since then. What they have scrolled meanwhile is theirs, and at the very top no browser holds
     *  the page still: what comes there is to be seen. */
    const settle = (least = 0.5) => {
      if (!anchors && held?.isConnected && list.scrollTop > 0) {
        const moved = from(held) - heldAt + (list.scrollTop - scrolledTo);
        if (Math.abs(moved) > least) list.scrollTop += moved;
      }
      remember();
    };
    // A few a frame: a screen full at once would be a late frame. In a grid that is a row.
    const send = () => {
      frame = 0;
      const news = { show: [...show].slice(0, sized ? 3 : 4), hide: [...hide] };
      news.show.forEach((slot) => show.delete(slot));
      hide.clear();
      for (const slot of news.show) drawn.add(slot);
      for (const slot of news.hide) {
        drawn.delete(slot);
        // One asked for and not drawn yet has no height worth keeping.
        if (!sized || !slot.childElementCount) continue;
        const high = slot.offsetHeight;
        heights.set(slot.dataset.post, high);
        slot.style.height = `${high}px`;
      }
      // One wanted again before Rust let it go is still there, and takes the room it needs.
      const kept = news.show;
      requestAnimationFrame(() => requestAnimationFrame(() => kept.forEach((slot) => slot.childElementCount && (slot.style.height = ''))));
      if (news.show.length || news.hide.length) tell({ show: news.show.map((slot) => slot.dataset.post), hide: news.hide.map((slot) => slot.dataset.post) });
      if (show.size) frame = requestAnimationFrame(send);
    };
    // A grid has several in every row, so it keeps less of what is off the screen drawn.
    const near = new IntersectionObserver((all) => {
      for (const { target, isIntersecting } of all) {
        show.delete(target);
        hide.delete(target);
        // One that was taken away isn't near. Its post may have a new place, which that says nothing about.
        if (!target.isConnected) {
          near.unobserve(target);
          sizes?.unobserve(target);
          seen.delete(target);
          continue;
        }
        if (isIntersecting && !drawn.has(target)) show.add(target);
        if (!isIntersecting && drawn.has(target)) hide.add(target);
      }
      frame ||= requestAnimationFrame(send);
    }, { root: list, rootMargin: sized ? '1200px 0px' : '600px 0px' });
    const sizes = anchors ? null : new ResizeObserver(() => settle());
    const seen = new Set();
    const gather = () => {
      slots = [...list.getElementsByClassName('slot')];
      for (const slot of slots) {
        if (seen.has(slot)) continue;
        seen.add(slot);
        if (slot.childElementCount) drawn.add(slot);
        const high = sized && heights.get(slot.dataset.post);
        if (high && !slot.childElementCount) slot.style.height = `${high}px`;
        near.observe(slot);
        sizes?.observe(slot);
      }
    };
    const changes = new MutationObserver((all) => {
      let fresh = false;
      for (const { target } of all) {
        if (target.classList.contains('slot')) {
          // What is taken away leaves a mark of Rust's own behind, so it is elements that count.
          if (target.childElementCount) target.style.height = '';
          else if (drawn.delete(target)) {
            // Emptied by news about an older place of the same post. Look again whether it is near.
            near.unobserve(target);
            near.observe(target);
          }
        } else fresh = true;
      }
      if (fresh) gather();
    });
    changes.observe(list, { childList: true, subtree: true });
    gather();
    // Back where they were. The post at the top counts for more than how far down it was.
    const back = () => {
      const slot = post && slots.find((slot) => slot.dataset.post === post[0]);
      if (slot) list.scrollTop += from(slot) - post[1];
      else list.scrollTop = top;
      remember();
    };
    if (top > 0) {
      back();
      requestAnimationFrame(back);
    }
    let told = 0;
    const scrolled = () => {
      told ||= requestAnimationFrame(() => {
        told = 0;
        // Something may have changed just before this frame, which would count as its place from now on.
        settle(ROUNDED);
        tell({ top: list.scrollTop, post: anchor?.dataset.post, offset });
      });
    };
    list.addEventListener('scroll', scrolled, { passive: true });
    return () => {
      for (const slot of slots) if (sized && slot.childElementCount) heights.set(slot.dataset.post, slot.offsetHeight);
      cancelAnimationFrame(frame);
      cancelAnimationFrame(told);
      near.disconnect();
      sizes?.disconnect();
      changes.disconnect();
      list.removeEventListener('scroll', scrolled);
    };
  }

  const toTop = (id) => {
    const list = by(id);
    if (!list) return;
    list.scrollTop = 0;
    list.focus({ preventScroll: true });
  };

  // --- Dialogs, focus and typing ---------------------------------------------------------------------------
  /** What was moved keeps the focus, on the button that moved it or, at an end, on its other one. */
  const follow = (...ids) => setTimeout(() => ids.map(by).find((one) => one && !one.disabled)?.focus(), 60);
  /** Puts the focus on the first thing in an element that takes it. */
  const enter = (id) => requestAnimationFrame(() => {
    const box = by(id);
    (box?.querySelector('button:not(:disabled), a[href], input, textarea, select') ?? box)?.focus();
  });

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

  /** Looks closer at the picture in an element: the wheel (also a trackpad's two fingers, which are a wheel with Ctrl), two
   *  fingers, or two taps or clicks. One finger or the mouse moves it around. Its middle is the element's, and `x` and `y`
   *  are how far it was moved from there. */
  function zoom(id) {
    const stage = by(id);
    if (!stage) return () => {};
    const [MOST, TWICE, SOON, APART, STILL] = [5, 2.5, 300, 30, 6];
    let now = { scale: 1, x: 0, y: 0 };
    let [began, moved, tapped] = [null, false, null];
    const fingers = new Map();
    const set = ({ scale, x, y }) => {
      const picture = stage.querySelector('img');
      if (!picture) return;
      scale = Math.min(MOST, Math.max(1, scale));
      // Never so far that its edge comes in past the element's.
      const room = (size, all) => Math.max(0, (size * scale - all) / 2);
      const [wide, high] = [room(picture.offsetWidth, stage.clientWidth), room(picture.offsetHeight, stage.clientHeight)];
      now = scale <= 1.001 ? { scale: 1, x: 0, y: 0 } : { scale, x: Math.min(wide, Math.max(-wide, x)), y: Math.min(high, Math.max(-high, y)) };
      picture.style.transform = now.scale > 1 ? `translate(${now.x}px, ${now.y}px) scale(${now.scale})` : '';
      if (now.scale > 1) picture.dataset.zoom = now.scale.toFixed(2);
      else delete picture.dataset.zoom;
    };
    const point = (event) => {
      const { left, top, width, height } = stage.getBoundingClientRect();
      return { x: event.clientX - left - width / 2, y: event.clientY - top - height / 2 };
    };
    /** As large as this, with what was under one point under another. */
    const closer = (from, scale, under, to = under) => {
      scale = Math.min(MOST, Math.max(1, scale));
      const more = scale / from.scale;
      return { scale, x: to.x - (under.x - from.x) * more, y: to.y - (under.y - from.y) * more };
    };
    const held = () => {
      const [a, b] = [...fingers.values()];
      return b ? { spread: Math.hypot(b.x - a.x, b.y - a.y), middle: { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 } } : { spread: 0, middle: a };
    };
    // Each move is reckoned from where it began, so that no errors pile up.
    const begin = () => (began = fingers.size ? { from: now, ...held() } : null);
    const on = {
      pointerdown: (event) => {
        if (event.button) return;
        moved = fingers.size > 0;
        fingers.set(event.pointerId, point(event));
        stage.setPointerCapture(event.pointerId);
        begin();
      },
      pointermove: (event) => {
        if (!fingers.has(event.pointerId)) return;
        fingers.set(event.pointerId, point(event));
        const { spread, middle } = held();
        const [x, y] = [middle.x - began.middle.x, middle.y - began.middle.y];
        if (Math.hypot(x, y) > STILL) moved = true;
        if (spread && began.spread) set(closer(began.from, began.from.scale * (spread / began.spread), began.middle, middle));
        else if (began.from.scale > 1) set({ ...began.from, x: began.from.x + x, y: began.from.y + y });
      },
      pointerup: (event) => {
        const at = fingers.get(event.pointerId);
        if (!fingers.delete(event.pointerId)) return;
        begin();
        if (fingers.size || moved) return;
        const soon = tapped && event.timeStamp - tapped.when < SOON && Math.hypot(at.x - tapped.at.x, at.y - tapped.at.y) < APART;
        tapped = soon ? null : { when: event.timeStamp, at };
        if (soon) set(now.scale > 1 ? { scale: 1, x: 0, y: 0 } : closer(now, TWICE, at));
      },
      pointercancel: (event) => fingers.delete(event.pointerId) && begin(),
      wheel: (event) => {
        event.preventDefault();
        set(closer(now, now.scale * Math.exp(-event.deltaY * (event.ctrlKey ? 0.01 : 0.002)), point(event)));
      },
    };
    for (const [what, then] of Object.entries(on)) stage.addEventListener(what, then, { passive: false });
    return () => Object.entries(on).forEach(([what, then]) => stage.removeEventListener(what, then));
  }

  /** Where a picture is pressed, as parts of its width and height. */
  function spot(id, tell) {
    const box = by(id);
    const pressed = (event) => {
      const picture = event.target.closest('.picture');
      if (!picture) return;
      const { left, top, width, height } = picture.getBoundingClientRect();
      tell({ x: (event.clientX - left) / width, y: (event.clientY - top) / height });
    };
    box?.addEventListener('click', pressed);
    return () => box?.removeEventListener('click', pressed);
  }

  // --- The server's terms ----------------------------------------------------------------------------------
  // Their words in elements of our own, so that nothing in them runs here, looks like the app or loads anything. What
  // isn't named is left out, but for the words in it.
  const TOLD = new Set('h1 h2 h3 h4 h5 h6 p div ul ol li dl dt dd a strong b em i u s small sub sup br hr blockquote pre code table caption thead tbody tfoot tr th td'.split(' '));
  const UNTOLD = new Set('head title script style template noscript iframe frame object embed form button input select textarea svg math canvas audio video'.split(' '));
  const NUMBERED = { ol: ['start', 'type'], li: ['value'], th: ['colspan', 'rowspan'], td: ['colspan', 'rowspan'] };
  /** What is in `<main>` of a page, in an element of the app. */
  function terms(id, html, origin) {
    const into = by(id);
    if (!into) return;
    const page = new DOMParser().parseFromString(html, 'text/html');
    /** Where a link leads, if that is a site or an email address. One to a place in the page itself has nowhere to go here. */
    const address = (link) => {
      try {
        const url = new URL(link, `${origin}/terms.html`);
        return link && !link.startsWith('#') && ['http:', 'https:', 'mailto:'].includes(url.protocol) ? url.href : null;
      } catch {
        return null;
      }
    };
    const copy = (from, to) => {
      for (const node of from.childNodes) {
        if (node.nodeType === Node.TEXT_NODE) to.append(node.data);
        if (node.nodeType !== Node.ELEMENT_NODE || UNTOLD.has(node.localName)) continue;
        if (!TOLD.has(node.localName)) {
          copy(node, to);
          continue;
        }
        const made = document.createElement(node.localName);
        for (const name of NUMBERED[node.localName] ?? []) if (node.hasAttribute(name)) made.setAttribute(name, node.getAttribute(name));
        const leads = node.localName === 'a' && address(node.getAttribute('href'));
        if (leads) Object.assign(made, { href: leads, target: '_blank', rel: 'noopener noreferrer nofollow' });
        copy(node, made);
        to.append(made);
      }
    };
    into.replaceChildren();
    copy(page.querySelector('main') ?? page.body, into);
  }

  const focus = (id) => requestAnimationFrame(() => {
    const field = by(id);
    // Someone who is in it already keeps their place, and what they have selected.
    if (!field || field === document.activeElement || matchMedia('(hover: none)').matches) return;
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

  /** Puts text in a field that is there already. While someone types, the field's own text counts and Rust only
   *  listens: a slow answer must not undo a letter. What a field starts with is its `initial_value`, never this:
   *  they may be typing before we are heard. */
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
  const takers = new Map();
  /** The videos that were picked, also once they are sent: a picture is taken from the file here. */
  const videos = new Map();
  let keys = 0;

  /** A video's size and length are for the page to find out: the server takes them as a claim and no more. One
   *  that says neither here can't be played here. */
  const measure = (file) => new Promise((yes) => {
    if (!/^(video|audio)\//.test(file.type)) return yes({});
    const video = document.createElement('video');
    const url = URL.createObjectURL(file);
    let over = false;
    const done = () => {
      if (over) return;
      over = true;
      clearTimeout(late);
      const about = { width: video.videoWidth || 0, height: video.videoHeight || 0, duration: Number.isFinite(video.duration) ? video.duration : 0 };
      video.removeAttribute('src');
      video.load();
      URL.revokeObjectURL(url);
      yes(about);
    };
    const late = setTimeout(done, 10000);
    video.preload = 'metadata';
    video.onerror = done;
    video.onloadedmetadata = () => {
      if (video.duration !== Infinity) return done();
      // A recording doesn't say how long it is until its end has been looked for.
      video.ondurationchange = () => Number.isFinite(video.duration) && done();
      video.currentTime = 1e10;
    };
    video.src = url;
  });

  /** A picture from a chosen video, a tenth of the way in, taken by another element as if it had been picked. */
  function still(key, into, seconds) {
    const file = videos.get(key);
    if (!file) return;
    const video = document.createElement('video');
    const url = URL.createObjectURL(file);
    let over = false;
    const end = (blob) => {
      if (over) return;
      over = true;
      clearTimeout(late);
      video.removeAttribute('src');
      video.load();
      URL.revokeObjectURL(url);
      // The video may have been taken out again meanwhile.
      if (blob && videos.has(key) && takers.has(into)) takers.get(into)([new File([blob], 'thumbnail.jpg', { type: 'image/jpeg' })]);
    };
    const late = setTimeout(end, 15000);
    video.muted = true;
    video.preload = 'auto';
    video.onerror = () => end();
    video.onloadeddata = () => (video.currentTime = seconds / 10);
    video.onseeked = () => {
      const scale = Math.min(1, 1280 / video.videoWidth, 1280 / video.videoHeight);
      const canvas = Object.assign(document.createElement('canvas'), { width: Math.max(1, Math.round(video.videoWidth * scale)), height: Math.max(1, Math.round(video.videoHeight * scale)) });
      canvas.getContext('2d').drawImage(video, 0, 0, canvas.width, canvas.height);
      canvas.toBlob(end, 'image/jpeg', 0.85);
    };
    video.src = url;
  }

  /** Shows a chosen video in `chosen-<key>`, from the file itself. */
  const preview = (key) => {
    const [video, file] = [by(`chosen-${key}`), videos.get(Number(key))];
    if (!video || !file) return () => {};
    const url = URL.createObjectURL(file);
    video.src = url;
    return () => {
      video.removeAttribute('src');
      video.load();
      URL.revokeObjectURL(url);
    };
  };

  /** Takes files for an element: what is pasted into it or dropped on it, and what `pick` chooses. */
  function attach(id, tell) {
    const box = by(id);
    if (!box) return () => {};
    const own = new Set();
    const take = async (files) => {
      // For a picture of one shape someone chooses first which part of it is taken. What can't be shown here goes as
      // it is, and the server says what it thinks of it.
      if (box.dataset.crop && files.length) {
        const image = await createImageBitmap(files[0]).catch(() => null);
        if (!image) return send(files.slice(0, 1));
        const key = ++keys;
        own.add(key);
        crops.set(key, { file: files[0], image, send });
        return tell({ crop: key, moves: await isMoving(files[0]) });
      }
      return send(files);
    };
    const send = async (files) => {
      const add = [];
      for (const file of files) {
        const key = ++keys;
        picked.set(key, { file, tell });
        if (file.type.startsWith('video/')) videos.set(key, file);
        own.add(key);
        add.push({ key, name: file.name, size: file.size, type: file.type, voice: file.voice, ...(file.voice ? {} : await measure(file)) });
      }
      if (add.length) tell({ add });
      // In a DM only what is encrypted leaves the page.
      if (box.dataset.secret) for (const { key, size } of add) if (size) await enclose(key);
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
    takers.set(id, take);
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
    if (!box.dataset.only) for (const [what, then] of on) box.addEventListener(what, then);
    return () => {
      on.forEach(([what, then]) => box.removeEventListener(what, then));
      own.forEach(unpick);
      if (choosers.get(id) === chooser) choosers.delete(id);
      if (takers.get(id) === take) takers.delete(id);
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

  /** Encrypts what was picked, in place. */
  async function enclose(key) {
    const item = picked.get(key);
    if (!item) return;
    try {
      const { blob, about } = await (await secrets()).close(item.file);
      item.file = blob;
      item.tell({ key, closed: about });
    } catch (error) {
      console.info('not encrypted:', error.message);
      item.tell({ key, failed: 'bad_request' });
    }
  }

  // --- Voice messages -----------------------------------------------------------------------------------------
  /** The longest one: `MAX_VOICE` in the protocol. */
  const SPOKEN = 15 * 60 * 1000;
  const recorders = new Map();
  /** Records for the element `id`, which takes files (`attach`), with the microphone `input`, from now until `recorded` or until it goes. */
  function record(about, tell) {
    const { id, input } = JSON.parse(about);
    let [stream, recorder, ticking, gone, begun, length] = [null, null, 0, false, 0, 0];
    const parts = [];
    const quiet = () => {
      clearInterval(ticking);
      stream?.getTracks().forEach((track) => track.stop());
    };
    const halt = () => {
      if (recorder?.state !== 'recording') return;
      length = Math.min(SPOKEN, performance.now() - begun);
      recorder.stop();
    };
    (async () => {
      try {
        stream = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: true, noiseSuppression: true, autoGainControl: true, ...(input ? { deviceId: { ideal: input } } : {}) } });
        if (gone) return quiet();
        const kind = ['audio/ogg;codecs=opus', 'audio/webm;codecs=opus', 'audio/webm', 'audio/mp4'].find((kind) => MediaRecorder.isTypeSupported(kind));
        recorder = new MediaRecorder(stream, { ...(kind && { mimeType: kind }), audioBitsPerSecond: 32000 });
        recorder.ondataavailable = ({ data }) => data.size && parts.push(data);
        const ended = new Promise((yes) => (recorder.onstop = yes)).then(quiet);
        recorders.set(id, async () => {
          halt();
          await ended;
          const type = (recorder.mimeType || 'audio/webm').split(';')[0];
          const file = new File(parts, `Voice message.${{ 'audio/ogg': 'ogg', 'audio/mp4': 'm4a' }[type] ?? 'webm'}`, { type });
          if (gone) return;
          if (!file.size) return tell({ failed: 'nothing' });
          file.voice = { length: Math.round(length), wave: await wave(file) };
          takers.get(id)?.([file]);
        });
        recorder.start();
        begun = performance.now();
        tell({ at: 0 });
        ticking = setInterval(() => {
          const at = performance.now() - begun;
          if (at >= SPOKEN) halt();
          if (recorder.state === 'recording' || at >= SPOKEN) tell({ at: Math.round(Math.min(at, SPOKEN)) });
        }, 250);
      } catch (error) {
        console.info('not recorded:', error.message);
        quiet();
        tell({ failed: { NotAllowedError: 'denied', SecurityError: 'denied', NotFoundError: 'missing' }[error.name] ?? 'nothing' });
      }
    })();
    return () => {
      gone = true;
      recorders.delete(id);
      halt();
      quiet();
    };
  }
  /** Ends a recording and gives it to what takes files there. */
  const recorded = (id) => recorders.get(id)?.();
  /** How loud it is in each of 48 parts, up to 255. */
  async function wave(file) {
    try {
      // At a low rate, or a long one would take a lot of memory.
      const sound = (await new OfflineAudioContext(1, 1, 8000).decodeAudioData(await file.arrayBuffer())).getChannelData(0);
      const loud = Array.from({ length: 48 }, (_, at) => {
        let most = 0;
        for (let n = Math.floor((sound.length * at) / 48); n < Math.floor((sound.length * (at + 1)) / 48); n++) most = Math.max(most, Math.abs(sound[n]));
        return most;
      });
      const top = Math.max(...loud, 0.05);
      return loud.map((one) => Math.round((one / top) * 255));
    } catch {
      return [];
    }
  }
  /** Tells how far the sound in this element is. */
  function spoken(id, tell) {
    const sound = by(id);
    if (!sound) return () => {};
    const say = () => {
      if (!sound.dataset.finding) tell({ on: !sound.paused && !sound.ended, at: sound.ended ? 0 : Math.round(sound.currentTime * 1000) });
    };
    const on = ['play', 'pause', 'ended', 'timeupdate', 'seeked'];
    on.forEach((what) => sound.addEventListener(what, say));
    return () => {
      on.forEach((what) => sound.removeEventListener(what, say));
      sound.pause();
    };
  }
  const speak = (id) => {
    const sound = by(id);
    if (sound?.paused) sound.play().catch((error) => console.info('not played:', error.message));
    else sound?.pause();
  };
  /** Goes on from a part of it, 0 to 1. A recording doesn't know how long it is until its end was looked for. */
  async function speakFrom(id, part, length) {
    const sound = by(id);
    if (!sound?.src) return;
    if (sound.readyState < 1) {
      sound.preload = 'metadata';
      await new Promise((yes) => sound.addEventListener('loadedmetadata', yes, { once: true }));
    }
    if (!Number.isFinite(sound.duration)) {
      sound.dataset.finding = 'true';
      await new Promise((yes) => {
        const late = setTimeout(yes, 3000);
        sound.addEventListener('durationchange', () => (clearTimeout(late), yes()), { once: true });
        sound.currentTime = 1e10;
      });
      delete sound.dataset.finding;
    }
    sound.currentTime = part * (Number.isFinite(sound.duration) ? sound.duration : length / 1000);
  }

  /** Gives files that are somewhere already to what takes files in the element with this ID. */
  async function carry(id, files) {
    try {
      const all = await Promise.all(files.map(async ({ url, key, kind, name, voice }) => {
        const blob = key ? await (await secrets()).open(url, key, kind) : await fetch(url).then((answer) => (answer.ok ? answer.blob() : Promise.reject(new Error(answer.status))));
        return Object.assign(new File([blob], name, { type: kind }), voice && { voice });
      }));
      takers.get(id)?.(all);
    } catch (error) {
      console.info('not carried over:', error.message);
      carriers.get(id)?.({ failed: true });
    }
  }
  const carriers = new Map();
  function carrying(id, tell) {
    carriers.set(id, tell);
    return () => carriers.delete(id);
  }

  // --- Messages from the old Purrlor --------------------------------------------------------------------------
  // The file is this line, the length of the index (4 bytes), the index as JSON, and then the files. `docs/importing.md`
  // says more. The page keeps it open and gives Rust one piece at a time.
  const BOOK = 'purrlor messages 1\n';
  /** The most messages and bytes of them in one piece. The server takes 512 KB of it encrypted. */
  const [PIECE, PIECE_BYTES] = [100, 150_000];
  const books = new Map();
  const bringers = new Map();
  const listed = (value) => (Array.isArray(value) ? value : []);
  const worded = (value, most) => (typeof value === 'string' ? value.slice(0, most) : '');
  const counted = (value) => (Number.isSafeInteger(value) && value >= 0 ? value : 0);

  async function readBook(file) {
    const start = BOOK.length + 4;
    const head = new Uint8Array(await file.slice(0, start).arrayBuffer());
    if (new TextDecoder().decode(head.subarray(0, BOOK.length)) !== BOOK || head.length < start) throw new Error('kind');
    const files = start + new DataView(head.buffer).getUint32(BOOK.length);
    if (files > file.size) throw new Error('short');
    const index = JSON.parse(await file.slice(start, files).text());
    const encoder = new TextEncoder();
    const talks = listed(index.talks).map((talk) => {
      const lines = listed(talk.messages).map((line) => ({
        at: counted(line.at), by: worded(line.by, 200), me: line.me === true, text: worded(line.text, 60_000),
        files: listed(line.files).slice(0, 10).map((one) => ({ name: worded(one.name, 200) || 'file', type: worded(one.type, 100), from: counted(one.from), size: counted(one.size) })),
        lost: listed(line.lost).slice(0, 10).map((name) => worded(name, 200)),
        reacted: listed(line.reacted).slice(0, 20).map((one) => [worded(listed(one)[0], 64), listed(listed(one)[1]).slice(0, 100).map((name) => worded(name, 200))]).filter(([what]) => what),
      }));
      const pieces = [];
      let bytes = 0;
      for (const line of lines) {
        const own = encoder.encode(JSON.stringify(line)).length;
        if (!pieces.length || pieces.at(-1).length === PIECE || bytes + own > PIECE_BYTES) {
          pieces.push([]);
          bytes = 0;
        }
        pieces.at(-1).push(line);
        bytes += own;
      }
      return { room: worded(talk.room, 300), name: worded(talk.name, 200) || 'Conversation', dm: talk.dm === true, people: listed(talk.people).slice(0, 100).map((name) => worded(name, 200)), pieces };
    }).filter((talk) => talk.pieces.length);
    if (!talks.length) throw new Error('empty');
    return { id: index.id, at: counted(index.at), talks, from: files };
  }

  /** Reads the file that is chosen for `id`. */
  function bring(id, tell) {
    const read = async (file, by) => {
      try {
        const book = await readBook(file);
        books.set(id, { file, tell, ...book });
        tell({ by, book: { id: book.id, at: book.at, talks: book.talks.map(({ pieces, ...talk }) => ({ ...talk, pieces: pieces.map((lines) => [lines[0].at, lines.length]) })) } });
      } catch (error) {
        console.info('not read:', error.message);
        tell({ failed: error.message });
      }
    };
    bringers.set(id, read);
    const chooser = document.createElement('input');
    chooser.type = 'file';
    chooser.onchange = async () => {
      const [file] = chooser.files;
      chooser.value = '';
      if (file) await read(file);
    };
    choosers.set(id, chooser);
    return () => {
      choosers.delete(id);
      bringers.delete(id);
      books.delete(id);
    };
  }

  // The old Purrlor runs beside this one, at /old/ of the same address: what it leaves in the browser can be taken from
  // there without a file, and who is signed in there needn't sign in again. `apps/web/src/app/oldVersion.ts`.
  const MOVED = 'purrlor-move';
  /** What it left, if anything, without making its database. */
  const moved = () => new Promise((done) => {
    const asked = indexedDB.open(MOVED);
    asked.onupgradeneeded = () => asked.transaction.abort();
    asked.onerror = (event) => {
      event.preventDefault();
      done(null);
    };
    asked.onsuccess = () => {
      const db = asked.result;
      const read = db.transaction('files').objectStore('files').get('moved');
      read.onsuccess = () => {
        db.close();
        done(read.result ?? null);
      };
      read.onerror = () => {
        db.close();
        done(null);
      };
    };
  });
  async function bringMoved(id) {
    const left = await moved().catch(() => null);
    if (left?.blob) await bringers.get(id)?.(left.blob, worded(left.by, 300));
  }
  const dropMoved = () => indexedDB.deleteDatabase(MOVED);
  const kept = (name) => {
    try {
      return localStorage.getItem(name) ?? '';
    } catch {
      return '';
    }
  };
  /** The session of whoever is signed in to the old one here, once: who signs out of this one stays out. */
  const oldSession = () => (kept('old-session') ? '' : kept('nekous_access_token'));
  const oldTaken = () => {
    try {
      localStorage.setItem('old-session', 'taken');
    } catch {}
  };
  const isOld = () => !!kept('nekous_access_token');

  function bringPiece(id, talk, piece) {
    const book = books.get(id);
    book?.tell({ piece: book.talks[talk]?.pieces[piece] ?? null, gone: true });
  }
  /** Has another element take one of its files, as if it had been picked for that. */
  function bringFile(id, into, from, size, name, type) {
    const book = books.get(id);
    if (book) takers.get(into)?.([new File([book.file.slice(book.from + from, book.from + from + size)], name, { type })]);
  }

  let loading = null;
  const secrets = async () => {
    if (!window.purrlorSecret) await (loading ??= script('secret.js').catch((error) => {
      loading = null;
      throw error;
    }));
    return window.purrlorSecret;
  };

  /** Files of DMs that are open now, by address: who shows one again doesn't fetch it again. */
  const opened = new Map();
  /** Opens an encrypted file and says where the page can show it from. */
  function unlock(about, tell) {
    const { url, key, kind } = JSON.parse(about);
    const one = opened.get(url) ?? { uses: 0, src: secrets().then((all) => all.open(url, key, kind)).then((blob) => URL.createObjectURL(blob)) };
    one.uses += 1;
    opened.set(url, one);
    one.src.then((src) => tell({ src }), (error) => {
      console.info('not opened:', error.message);
      if (opened.get(url) === one) opened.delete(url);
      tell({ failed: true });
    });
    return () => {
      if (--one.uses) return;
      if (opened.get(url) === one) opened.delete(url);
      one.src.then((src) => URL.revokeObjectURL(src), () => {});
    };
  }

  /** Has the browser save something under a name. */
  function download(src, name) {
    const link = Object.assign(document.createElement('a'), { href: src, download: name });
    document.body.append(link);
    link.click();
    link.remove();
  }
  /** Opens an encrypted file for a ZIP file of them. Nothing in that is made smaller: pictures and videos are already. */
  async function pack(parts, name, url, key) {
    try {
      const all = await secrets();
      parts.push(await all.part(name, await all.open(url, [...key], 'application/octet-stream')));
      return true;
    } catch (error) {
      console.info('not packed:', error.message);
      return false;
    }
  }
  const packed = (parts, name, text) => void secrets().then(async (all) => {
    const src = URL.createObjectURL(all.zip([await all.part('messages.json', new Blob([text])), ...parts]));
    download(src, name);
    setTimeout(() => URL.revokeObjectURL(src), 60_000);
  });
  function saveText(name, text) {
    const src = URL.createObjectURL(new Blob([text], { type: name.endsWith('.json') ? 'application/json' : 'text/plain;charset=utf-8' }));
    download(src, name);
    setTimeout(() => URL.revokeObjectURL(src), 60_000);
  }

  // --- Choosing a part of a picture ------------------------------------------------------------------------
  /** Pictures someone is choosing a part of, by key. */
  const crops = new Map();
  /** Whether it is an animation, of which a part would be one still picture. */
  async function isMoving(file) {
    if (file.type === 'image/gif') return true;
    const start = new TextDecoder('latin1').decode(await file.slice(0, 4096).arrayBuffer());
    return /ANIM|acTL|avis/.test(start);
  }
  /** Shows the picture in the canvas of this element, to be moved and made larger until the frame holds the right part. */
  function crop(id, tell) {
    const box = by(id);
    const item = crops.get(Number(box?.dataset.key));
    if (!item) return () => {};
    const [canvas, zoom] = [box.querySelector('canvas'), box.querySelector('input')];
    const ratio = Number(box.dataset.ratio);
    /** How often it was turned, how far in it is, and where the middle of the frame is, as a part of the picture. */
    const at = Object.assign(item, { ratio, turns: 0, zoom: 1, x: 0.5, y: 0.5 });
    const EDGE = 16;
    const draw = () => {
      const [wide, high] = [canvas.clientWidth, canvas.clientHeight];
      if (!wide) return;
      const sharp = devicePixelRatio || 1;
      canvas.width = Math.round(wide * sharp);
      canvas.height = Math.round(high * sharp);
      const width = Math.min(wide - 2 * EDGE, (high - 2 * EDGE) * ratio);
      const height = width / ratio;
      at.frame = width;
      const pen = canvas.getContext('2d');
      pen.scale(sharp, sharp);
      pen.translate(wide / 2, high / 2);
      paint(pen, at, width);
      // What is outside the frame is left out.
      pen.fillStyle = 'rgb(0 0 0 / 0.6)';
      pen.beginPath();
      pen.rect(-wide / 2, -high / 2, wide, high);
      pen.rect(-width / 2, -height / 2, width, height);
      pen.fill('evenodd');
      pen.strokeStyle = '#fff';
      pen.lineWidth = 2;
      pen.strokeRect(-width / 2, -height / 2, width, height);
    };
    const move = (x, y) => {
      const { width, height, scale } = shape(at, at.frame);
      at.x -= x / (width * scale);
      at.y -= y / (height * scale);
      settle(at);
      draw();
    };
    const closer = (value) => {
      at.zoom = Math.min(8, Math.max(1, value));
      zoom.value = at.zoom;
      settle(at);
      draw();
    };
    const fingers = new Map();
    const spread = () => {
      const [a, b] = [...fingers.values()];
      return Math.hypot(a.x - b.x, a.y - b.y);
    };
    const down = (event) => {
      canvas.setPointerCapture(event.pointerId);
      fingers.set(event.pointerId, { x: event.clientX, y: event.clientY });
    };
    const drag = (event) => {
      const last = fingers.get(event.pointerId);
      if (!last) return;
      const before = fingers.size === 2 && spread();
      const now = { x: event.clientX, y: event.clientY };
      fingers.set(event.pointerId, now);
      if (before) closer(at.zoom * (spread() / before));
      move((now.x - last.x) / fingers.size, (now.y - last.y) / fingers.size);
    };
    const up = (event) => fingers.delete(event.pointerId);
    const wheel = (event) => {
      event.preventDefault();
      closer(at.zoom * Math.exp(-event.deltaY / 400));
    };
    const keys = { ArrowLeft: [10, 0], ArrowRight: [-10, 0], ArrowUp: [0, 10], ArrowDown: [0, -10] };
    const key = (event) => {
      if (keys[event.key]) move(...keys[event.key]);
      else if (event.key === '+' || event.key === '=') closer(at.zoom * 1.1);
      else if (event.key === '-') closer(at.zoom / 1.1);
      else return;
      event.preventDefault();
    };
    const slide = () => closer(Number(zoom.value));
    // The window can be inside a form, which this isn't a part of.
    const enter = (event) => event.key === 'Enter' && event.preventDefault();
    const turn = (event) => {
      if (!event.target.closest('[data-turn]')) return;
      at.turns = (at.turns + 1) % 4;
      [at.x, at.y] = [1 - at.y, at.x];
      settle(at);
      draw();
    };
    const on = [[canvas, 'pointerdown', down], [canvas, 'pointermove', drag], [canvas, 'pointerup', up], [canvas, 'pointercancel', up], [canvas, 'wheel', wheel], [canvas, 'keydown', key], [zoom, 'input', slide], [zoom, 'keydown', enter], [box, 'click', turn]];
    for (const [where, what, then] of on) where.addEventListener(what, then, what === 'wheel' ? { passive: false } : undefined);
    const sized = new ResizeObserver(draw);
    sized.observe(canvas);
    settle(at);
    tell({ ready: true });
    return () => sized.disconnect();
  }
  /** The picture's sides as it is turned, and how large it is drawn for a frame this wide. */
  function shape({ image, turns, ratio, zoom }, frame) {
    const [width, height] = turns % 2 ? [image.height, image.width] : [image.width, image.height];
    return { width, height, scale: Math.max(frame / width, frame / ratio / height) * zoom };
  }
  /** Keeps the frame inside the picture. */
  function settle(at) {
    const { width, height, scale } = shape(at, 1);
    const [x, y] = [1 / (2 * width * scale), 1 / at.ratio / (2 * height * scale)];
    at.x = Math.min(1 - x, Math.max(x, at.x));
    at.y = Math.min(1 - y, Math.max(y, at.y));
  }
  /** Draws it around the middle of the frame. */
  function paint(pen, at, frame) {
    const { width, height, scale } = shape(at, frame);
    pen.save();
    pen.translate((0.5 - at.x) * width * scale, (0.5 - at.y) * height * scale);
    pen.rotate((at.turns * Math.PI) / 2);
    pen.scale(scale, scale);
    pen.imageSmoothingQuality = 'high';
    pen.drawImage(at.image, -at.image.width / 2, -at.image.height / 2);
    pen.restore();
  }
  /** Goes on with the part that was chosen, at most this wide, or with the file as it was. */
  async function cropped(key, most) {
    const item = crops.get(key);
    if (!item) return;
    let file = item.file;
    if (most) {
      // No larger than that part really is.
      const width = Math.max(1, Math.round(Math.min(most, 1 / shape(item, 1).scale)));
      const canvas = Object.assign(document.createElement('canvas'), { width, height: Math.max(1, Math.round(width / item.ratio)) });
      const pen = canvas.getContext('2d');
      pen.translate(canvas.width / 2, canvas.height / 2);
      paint(pen, item, width);
      const blob = await new Promise((yes) => canvas.toBlob(yes, 'image/webp', 0.92));
      if (blob) file = new File([blob], `${file.name.replace(/\.[^.]*$/, '')}.${blob.type.split('/')[1]}`, { type: blob.type });
    }
    unpick(key);
    item.send([file]);
  }

  const unpick = (key) => {
    crops.get(key)?.image.close();
    crops.delete(key);
    picked.get(key)?.sending?.abort();
    picked.delete(key);
    videos.delete(key);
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

  /** Writes into a field where the cursor is, and lets Rust hear it. */
  function insert(id, text, start = by(id)?.selectionStart) {
    const field = by(id);
    if (!field) return;
    const end = field.selectionEnd ?? field.value.length;
    field.setRangeText(text, start ?? end, end, 'end');
    field.dispatchEvent(new Event('input', { bubbles: true }));
    field.focus();
  }

  /** The same in place of what was begun before the cursor, if that is still what is there. */
  function complete(id, begun, text) {
    const field = by(id);
    const end = field?.selectionEnd;
    if (!field || !field.value.slice(0, end).endsWith(begun)) return;
    // There may be a space behind it already.
    insert(id, field.value[end] === ' ' ? text.trimEnd() : text, end - begun.length);
  }

  /** Where the cursor of a field is whenever it moves, or -1 while something is selected. And the emoji found for it. */
  const carets = new Map();
  const caret = (id, tell) => {
    let was;
    const look = (event) => {
      const field = by(id);
      if (!field || document.activeElement !== field) return;
      const at = field.selectionStart === field.selectionEnd ? field.selectionStart : -1;
      // After a letter Rust has guessed, and may be wrong.
      if (at !== was || event.type === 'input') tell({ at: (was = at) });
    };
    const on = ['selectionchange', 'input', 'keyup', 'click'];
    for (const what of on) document.addEventListener(what, look);
    carets.set(id, tell);
    return () => {
      for (const what of on) document.removeEventListener(what, look);
      if (carets.get(id) === tell) carets.delete(id);
    };
  };

  /** Finds emoji by name for a field, and fetches them first if nobody has yet. */
  let names;
  function findEmoji(id, words, most) {
    names ??= window.purrlorEmoji ? Promise.resolve() : script('emoji.js');
    names.then(() => carets.get(id)?.({ emoji: window.purrlorEmoji.find(words, most) }), () => (names = null));
  }
  const near = (id) => by(id)?.scrollIntoView({ block: 'nearest' });

  /** In a feed, pressing the words of a post opens it. A link, a button or a spoiler among them does what it does, and words
   *  that are being selected or copied stay. */
  addEventListener('click', (event) => {
    const words = event.target.closest?.('[data-opens]');
    if (!words || event.defaultPrevented || event.target.closest('a, button, pre, summary') || !getSelection().isCollapsed) return;
    words.closest('article')?.querySelector('a.when')?.click();
  });

  /** A video in a post begins again when it is over, and stops once it is off the screen. */
  const playing = new IntersectionObserver((all) => {
    for (const { target, isIntersecting } of all) {
      if (isIntersecting) continue;
      target.pause();
      playing.unobserve(target);
    }
  });
  addEventListener('play', ({ target }) => {
    if (!target.matches?.('.post .files video')) return;
    target.loop = true;
    playing.observe(target);
  }, true);

  /** One video or sound at a time. The pictures of a call go on whatever else plays. */
  addEventListener('play', (event) => 'who' in event.target.dataset || document.querySelectorAll('video:not([data-who]), audio').forEach((other) => other !== event.target && other.pause()), true);
  /** A file that plays in a message or a post stops once it is scrolled away. Voice messages go on. */
  const passing = new IntersectionObserver((all) => all.forEach(({ isIntersecting, target }) => {
    if (isIntersecting || target === document.pictureInPictureElement) return;
    target.pause();
    passing.unobserve(target);
  }));
  addEventListener('play', ({ target }) => target.matches('video.video, .sound audio') && passing.observe(target), true);

  // --- Videos and stories -------------------------------------------------------------------------------------
  const calm = () => matchMedia('(prefers-reduced-motion: reduce)').matches;
  /** Plays, and without sound if the browser won't have it with. `muted` hears about that. */
  const start = (video, muted) => video.play()?.catch((error) => {
    if (error.name !== 'NotAllowedError' || video.muted) return;
    video.muted = true;
    muted();
    video.play()?.catch(() => {});
  });

  // A video's address runs out after an hour or two. The player then asks for a new one and goes on where it was.
  const players = new Map();
  /** An address with less than this left isn't started on. */
  const SPARE = 60 * 1000;
  function player(id, tell) {
    const video = by(id);
    if (!video) return () => {};
    let [at, until, wants, loading, asked, failures, seen] = [0, 0, !calm(), true, true, 0, false];
    const again = () => {
      if (asked) return;
      asked = true;
      tell({ again: true });
    };
    const fresh = () => until - Date.now() > SPARE || again();
    const on = {
      play: () => {
        wants = true;
        fresh();
      },
      pause: () => !video.error && !loading && (wants = false),
      seeking: () => {
        if (!loading) at = video.currentTime;
        fresh();
      },
      waiting: fresh,
      stalled: fresh,
      timeupdate: () => {
        if (loading || video.error) return;
        if (video.currentTime !== at) failures = 0;
        at = video.currentTime;
        // Watched once it really plays, not when its page opens.
        if (!seen && !video.paused && at > 0) tell({ seen: (seen = true) });
      },
      ended: () => {
        wants = false;
        tell({ ended: true });
      },
      volumechange: () => !video.muted && tell({ muted: false }),
      loadedmetadata: () => {
        loading = false;
        if (at) video.currentTime = at;
        if (wants) start(video, () => tell({ muted: true }));
      },
      error: () => {
        if (!video.getAttribute('src')) return;
        loading = true;
        if (++failures > 2) return tell({ broken: true });
        asked = false;
        again();
      },
    };
    for (const [what, then] of Object.entries(on)) video.addEventListener(what, then);
    // The arrows go five seconds, and space plays and pauses. Not every browser's own controls do that, and none
    // may do it twice: Chromium's hear space when it is let go.
    const keys = (event) => {
      if (event.target !== video || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
      if (![' ', 'ArrowLeft', 'ArrowRight'].includes(event.key)) return;
      event.preventDefault();
      event.stopPropagation();
      if (event.type === 'keyup') return;
      if (event.key !== ' ') video.currentTime += event.key === 'ArrowLeft' ? -5 : 5;
      else if (event.repeat) return;
      else if (video.paused) start(video, () => tell({ muted: true }));
      else video.pause();
    };
    for (const what of ['keydown', 'keyup']) addEventListener(what, keys, true);
    players.set(id, (url, ends, from) => {
      asked = false;
      if (!url) return;
      [until, loading] = [ends, true];
      // Another file, such as the next part of a replay.
      if (from != null) [at, wants, failures] = [from, true, 0];
      video.src = url;
    });
    if (!matchMedia('(hover: none)').matches) video.focus({ preventScroll: true });
    tell({ ready: true });
    return () => {
      players.delete(id);
      for (const what of ['keydown', 'keyup']) removeEventListener(what, keys, true);
      for (const [what, then] of Object.entries(on)) video.removeEventListener(what, then);
      video.pause();
      video.removeAttribute('src');
      video.load();
    };
  }
  /** Where a player's video is now, and until when. Without an address it may ask again later. With `from` it is
   *  another file, which plays from that second. */
  const source = (id, url, until, from) => players.get(id)?.(url, until, from);
  const sound = (id) => {
    const video = by(id);
    if (!video) return;
    video.muted = false;
    video.play()?.catch(() => {});
  };

  /** One story on the screen: how long it stays, what presses and keys do, and when it has run out. */
  function story(about, tell) {
    const { id, seconds, left } = JSON.parse(about);
    const stage = by(id);
    if (!stage) return () => {};
    const video = stage.querySelector('video');
    const bar = stage.closest('dialog').querySelector('[data-bar]');
    const still = calm();
    let [down, spent, last, stopped, over] = [0, 0, Date.now(), false, false];
    const paused = () => down > 0 || stopped || document.visibilityState !== 'visible';
    const say = (news) => {
      if (over) return;
      if (!news.muted && !news.shown && !news.paused) over = true;
      tell(news);
    };
    const show = (part) => !still && bar && (bar.style.transform = `scaleX(${Math.min(1, part)})`);
    const mind = () => {
      last = Date.now();
      tell({ paused: stopped });
      if (!video) return;
      if (paused()) video.pause();
      else start(video, () => tell({ muted: true }));
    };
    // A picture's time starts once it is there.
    const there = () => {
      if (video) return video.readyState >= 2;
      const picture = stage.querySelector('img');
      return picture ? picture.complete && picture.naturalWidth > 0 : !stage.dataset.picture;
    };
    let shown = false;
    const look = () => !shown && there() && say({ shown: (shown = true) });
    const tick = setInterval(() => {
      const now = Date.now();
      const passed = Math.min(now - last, 250);
      last = now;
      look();
      if (video) return show(video.duration ? video.currentTime / video.duration : 0);
      if (paused() || !shown) return;
      spent += passed;
      show(spent / (seconds * 1000));
      if (spent >= seconds * 1000) say({ next: true });
    }, 100);
    const gone = setTimeout(() => say({ gone: true }), left * 1000);
    const press = (event) => {
      if (event.button || event.target.closest('button, a, input')) return;
      down = Date.now();
      mind();
    };
    const lift = (event) => {
      if (!down) return;
      const held = Date.now() - down;
      down = 0;
      mind();
      if (event.type !== 'pointerup' || held > 300) return;
      const box = stage.getBoundingClientRect();
      say(event.clientX - box.left < box.width / 3 ? { prev: true } : { next: true });
    };
    const key = (event) => {
      if (event.key === 'ArrowLeft') say({ prev: true });
      else if (event.key === 'ArrowRight') say({ next: true });
      else if (event.key === ' ' && !event.target.closest('button, a')) {
        stopped = !stopped;
        mind();
      } else return;
      event.preventDefault();
    };
    const toggle = () => {
      stopped = !stopped;
      mind();
    };
    const window_ = stage.closest('dialog');
    const failed = (event) => event.target.matches?.('img, video') && event.target.getAttribute('src') && say({ failed: true });
    const ended = () => say({ next: true });
    const menu = (event) => event.preventDefault();
    stage.addEventListener('pointerdown', press);
    addEventListener('pointerup', lift);
    addEventListener('pointercancel', lift);
    window_.addEventListener('keydown', key);
    stage.addEventListener('error', failed, true);
    stage.addEventListener('contextmenu', menu);
    stage.addEventListener('pause-story', toggle);
    document.addEventListener('visibilitychange', mind);
    video?.addEventListener('ended', ended);
    // Its address may only come now.
    video?.addEventListener('loadeddata', mind);
    stage.focus({ preventScroll: true });
    show(0);
    look();
    if (video && !paused()) start(video, () => tell({ muted: true }));
    return () => {
      over = true;
      clearInterval(tick);
      clearTimeout(gone);
      stage.removeEventListener('pointerdown', press);
      removeEventListener('pointerup', lift);
      removeEventListener('pointercancel', lift);
      window_.removeEventListener('keydown', key);
      stage.removeEventListener('error', failed, true);
      stage.removeEventListener('contextmenu', menu);
      stage.removeEventListener('pause-story', toggle);
      document.removeEventListener('visibilitychange', mind);
      video?.removeEventListener('ended', ended);
      video?.removeEventListener('loadeddata', mind);
      video?.pause();
    };
  }
  /** The viewer's own pause button. */
  const pauseStory = (id) => by(id)?.dispatchEvent(new Event('pause-story'));

  /** Makes the back button close what is on top, instead of leaving the page under it. */
  function backstep(_, tell) {
    history.pushState({ depth: (history.state?.depth ?? 0) + 1, over: true }, '', location.pathname);
    const pop = () => tell({ close: true });
    addEventListener('popstate', pop);
    return () => {
      removeEventListener('popstate', pop);
      if (history.state?.over) history.back();
    };
  }

  // --- Calls ------------------------------------------------------------------------------------------------
  // What makes them is large, so a browser fetches it when someone first needs it. The desktop app has it in its page.
  let hears = null;
  let calls = null;
  const script = (name) => new Promise((yes, no) => {
    const element = document.createElement('script');
    element.src = new URL(name, from);
    element.onload = yes;
    element.onerror = () => {
      element.remove();
      no(new Error(`${name} couldn't be fetched`));
    };
    document.head.append(element);
  });
  const calling = () => (calls ??= (window.purrlorCalls ? Promise.resolve() : script('call.js')).then(() => window.purrlorCalls({ script, tell: (news) => hears?.(news) })).catch((error) => {
    calls = null;
    throw error;
  }));
  /** Does one of the things in call.js. */
  const voice = (what, ...about) => void calling().then((all) => all[what](...about), () => what === 'join' && hears?.({ call: about[0].call, over: 'lost' }));
  /** One of the things in call.js or live.js that go on telling. */
  const ongoing = (what, load = calling) => (about, tell) => {
    let [over, end] = [false, null];
    load().then((all) => over || (end = all[what](about, tell)), () => tell({ unfetched: true }));
    return () => {
      over = true;
      end?.();
    };
  };
  const heard = (_, tell) => {
    hears = tell;
    return () => {
      if (hears !== tell) return;
      hears = null;
      calls?.then((all) => all.leave());
    };
  };

  const side = (event) => (event.button === 3 ? 'Mouse4' : event.button === 4 ? 'Mouse5' : '');
  const listening = (on) => {
    for (const [what, then] of on) addEventListener(what, then, true);
    return () => on.forEach(([what, then]) => removeEventListener(what, then, true));
  };
  /** Says when one of these keys goes down or up, and keeps a mouse's side buttons from going back and forward. */
  function hotkeys(about, tell) {
    const codes = new Set(JSON.parse(about));
    const say = (code, event, down) => codes.has(code) && tell({ code, down, ctrl: event.ctrlKey, alt: event.altKey, shift: event.shiftKey });
    const key = (event) => event.repeat || say(event.code, event, event.type === 'keydown');
    const mouse = (event) => {
      const code = side(event);
      if (!codes.has(code)) return;
      event.preventDefault();
      if (event.type !== 'auxclick') say(code, event, event.type === 'mousedown');
    };
    // Nothing held is let go of here once another window has the keys.
    const away = (event) => event.target === window && tell({ away: true });
    const focus = () => setTimeout(() => tell({ typing: !!document.activeElement?.closest?.('input, textarea, select, [contenteditable]') }));
    focus();
    return listening([['keydown', key], ['keyup', key], ['mousedown', mouse], ['mouseup', mouse], ['auxclick', mouse], ['focusin', focus], ['focusout', focus], ['blur', away]]);
  }
  /** The next key or side button, whatever it would do otherwise. A modifier alone is a key, such as Right Ctrl; with
   *  `combos` it waits for the key it goes with. Escape is for changing one's mind. */
  function press(combos, tell) {
    const modifier = (event) => /^(Control|Alt|Shift|Meta)/.test(event.code);
    let done = false;
    const finish = (key) => done || tell({ key: ((done = true), key) });
    const stop = (event) => {
      event.preventDefault();
      event.stopImmediatePropagation();
    };
    const down = (event) => {
      stop(event);
      if (event.code === 'Escape') return finish('');
      if (combos && modifier(event)) return;
      finish(combos ? [event.ctrlKey && 'Ctrl', event.altKey && 'Alt', event.shiftKey && 'Shift', event.code].filter(Boolean).join('+') : event.code);
    };
    const up = (event) => {
      stop(event);
      if (combos && modifier(event)) finish(event.code);
    };
    const mouse = (event) => {
      if (!side(event)) return;
      stop(event);
      if (event.type === 'mousedown') finish(side(event));
    };
    return listening([['keydown', down], ['keyup', up], ['mousedown', mouse], ['mouseup', mouse], ['auxclick', mouse]]);
  }
  /** Lets an element have the whole screen, or gives it back. */
  const whole = (id) => (document.fullscreenElement ? document.exitFullscreen() : by(id)?.requestFullscreen?.())?.catch(() => {});

  // What a call plays together is in together.js.
  let shared = null;
  const sharing = () => (shared ??= (window.purrlorTogether ? Promise.resolve() : script('together.js')).then(() => window.purrlorTogether({ by })).catch((error) => {
    shared = null;
    throw error;
  }));
  const together = (what, ...about) => void sharing().then((all) => all[what](...about), () => {});

  // --- Live streams -----------------------------------------------------------------------------------------
  // The player and streaming from here are in live.js, fetched when someone first needs them.
  let airs = null;
  let streaming = null;
  const lives = () => (streaming ??= (window.purrlorLive ? Promise.resolve() : script('live.js')).then(() => window.purrlorLive({ by, script, start, give: (id, file) => takers.get(id)?.([file]), tell: (news) => airs?.(news) })).catch((error) => {
    streaming = null;
    throw error;
  }));
  /** Does one of the things in live.js. */
  const live = (what, ...about) => void lives().then((all) => all[what](...about), () => airs?.({ unfetched: true }));
  /** What streaming from here has to say. When nobody listens any more, such as after signing out, it ends. */
  const onair = (_, tell) => {
    airs = tell;
    return () => {
      if (airs !== tell) return;
      airs = null;
      streaming?.then((all) => all.stop());
    };
  };

  // --- The page itself -------------------------------------------------------------------------------------
  /** How long without a touch before nobody is taken to be there. */
  const IDLE = 5 * 60 * 1000;

  /** Says when the page is looked at, when nobody has touched it for a while, when the network is back, where
   *  the back button went, and whether there is room for one pane or more. */
  function watch(_, tell) {
    const narrow = matchMedia('(max-width: 760px)');
    const wide = () => tell({ narrow: narrow.matches });
    const seen = () => tell({ looking: document.visibilityState === 'visible' && document.hasFocus() });
    const online = () => tell({ online: true });
    const moved = () => tell({ moved: location.pathname });
    const on = [[document, 'visibilitychange', seen], [window, 'focus', seen], [window, 'blur', seen], [window, 'pageshow', seen], [window, 'online', online], [window, 'popstate', moved], [narrow, 'change', wide]];
    for (const [where, what, then] of on) where.addEventListener(what, then);
    let [last, idle] = [Date.now(), false];
    const stir = () => {
      last = Date.now();
      if (idle) tell({ idle: (idle = false) });
    };
    const still = setInterval(() => !idle && Date.now() - last > IDLE && tell({ idle: (idle = true) }), 30000);
    // N writes a post: where one is written on the screen, or else in one's feed.
    const post = () => [...document.querySelectorAll('textarea[id^="post-"][id$="-text"]')].find((field) => field.offsetParent);
    const write = (event) => {
      if (event.key.toLowerCase() !== 'n' || event.ctrlKey || event.metaKey || event.altKey || event.repeat || event.defaultPrevented || event.isComposing) return;
      if (event.target.closest?.('input, textarea, select, [contenteditable]') || document.querySelector('dialog[open], [role="menu"]')) return;
      event.preventDefault();
      if (!post()) tell({ write: true });
      const until = Date.now() + 3000;
      const look = () => {
        const field = post();
        if (!field) return Date.now() < until && requestAnimationFrame(look);
        field.scrollIntoView({ block: 'center' });
        field.focus();
      };
      look();
    };
    addEventListener('keydown', write);
    const touches = ['pointerdown', 'pointermove', 'keydown', 'wheel', 'touchstart'];
    for (const what of touches) addEventListener(what, stir, { capture: true, passive: true });
    seen();
    wide();
    // Where the list of members would lie over the chat (app.css), it waits to be asked for.
    tell({ room: !matchMedia('(max-width: 1000px)').matches });
    tell({ dense: document.documentElement.dataset.density === 'irc' });
    return () => {
      clearInterval(still);
      removeEventListener('keydown', write);
      touches.forEach((what) => removeEventListener(what, stir, { capture: true }));
      on.forEach(([where, what, then]) => where.removeEventListener(what, then));
    };
  }

  // How many places back are in the app is kept with each, so that "back" never leaves it.
  const go = (path, replace) => {
    if (location.pathname === path) return;
    const depth = history.state?.depth ?? 0;
    history[replace ? 'replaceState' : 'pushState']({ depth: replace ? depth : depth + 1 }, '', path);
  };
  const back = (otherwise) => {
    if (history.state?.depth > 0) return history.back();
    history.replaceState(history.state, '', otherwise);
    dispatchEvent(new PopStateEvent('popstate'));
  };
  const title = (text) => (document.title = text);
  /** The sound of a message that was sent or has come. */
  const ring = async (style, incoming, volume) => {
    try {
      if (!window.purrlorSound) await script('sounds.js');
      window.purrlorSound(style, incoming, volume);
    } catch (error) {
      console.info('no sound:', error.message);
    }
  };
  // --- How it looks, now and the next time before anything is drawn -------------------------------------------
  const stored = (what) => {
    try {
      return localStorage.getItem(what);
    } catch {
      return null;
    }
  };
  const putBy = (what, value) => {
    try {
      value === null ? localStorage.removeItem(what) : localStorage.setItem(what, value);
    } catch {}
  };
  const reports = (on) => putBy('reports', on ? null : 'off');
  /** What was chosen in the old app in this browser, as notes of this one, and the rooms and categories it is about. */
  function oldChoices() {
    const read = (name) => {
      try {
        return JSON.parse(stored(name)) ?? {};
      } catch {
        return {};
      }
    };
    const notes = [];
    const note = (name, text) => text && notes.push([name, text]);
    const percent = (loud) => (loud >= 0 && loud <= 1 ? Math.round(loud * 100) : undefined);
    const audio = read('nekous_audio_settings');
    if (stored('nekous_audio_settings')) {
      note('sounds', [String(audio.messageSoundStyle ?? ''), percent(audio.messageSoundVolume), audio.messageSentSound === false && '-sent', audio.messageReceivedSound === false && '-received', audio.messageReceivedOnlyAway === true && 'away'].filter((part) => part || part === 0).join(' '));
    }
    const text = (what) => (typeof what === 'string' && what ? what : undefined);
    const yes = (what) => (typeof what === 'boolean' ? what : undefined);
    const loud = (name) => percent(Number(stored(name) || undefined));
    // What isn't there stays as it is here: JSON leaves it out.
    const voice = JSON.stringify({
      input: text(audio.inputDeviceId), output: text(audio.outputDeviceId), echo: yes(audio.echoCancellation), noise: yes(audio.noiseSuppression), gain: yes(audio.autoGainControl), loud: percent(audio.outputVolume),
      talk: stored('nekous_ptt_enabled') === 'true' || undefined, key: text(stored('nekous_ptt_key')), mute: text(stored('nekous_mute_key')), deafen: text(stored('nekous_deafen_key')),
      sound: stored('purrlor_screen_share_system_audio') === 'true' || undefined, film: loud('nekous_watch_together_volume'), music: loud('nekous_listen_together_volume'),
    });
    if (voice !== '{}') note('voice', voice);
    const [shuffle, repeat] = [stored('nekous_music_shuffle') === '1', stored('nekous_music_repeat')];
    if (shuffle || repeat) note('music', `${shuffle ? 'shuffled' : 'ordered'} ${/^(all|one)$/.test(repeat) ? repeat : 'off'} 100`);
    if (stored('nekous_ticker') === 'off') note('ticker', 'off');
    if (stored('nekous_page_effects_off') === '1') note('no effects', '1');
    if (stored('nekous_member_list_hidden') === 'true') note('members', 'hidden');
    if (stored('nekous_install_hint_dismissed') === '1') note('install hint', 'gone');
    if (stored('nekous_error_reports_off') === '1') {
      note('reports', 'off');
      reports(false);
    }
    const names = (all) => listed(all).filter((name) => typeof name === 'string');
    const folded = [];
    try {
      const start = 'nekous_collapsed_categories:';
      for (const key of Object.keys(localStorage)) if (key.startsWith(start)) folded.push([key.slice(start.length), names(read(key))]);
    } catch {}
    return JSON.stringify({ notes, nsfw: names(read('nu.nsfwAccepted')), folded });
  }
  const looks = { theme: '', accent: '', drawing: null, density: null };
  /** A look of one's own (themes.js), as a style sheet after all others. */
  let worn = null;
  /** Whether this device draws without a graphics card, or its owner wants less to move. Asked about once a day. */
  const weak = () => {
    if (matchMedia('(prefers-reduced-motion: reduce)').matches) return true;
    const [was, until] = JSON.parse(stored('weak') ?? '[false, 0]');
    if (until < Date.now()) {
      putBy('weak', JSON.stringify([was, Date.now() + 86_400_000]));
      setTimeout(() => {
        const gl = document.createElement('canvas').getContext('webgl');
        const info = gl?.getExtension('WEBGL_debug_renderer_info');
        const now = !gl || /swiftshader|llvmpipe|softpipe|software|basic render/i.test(String(gl.getParameter(info ? info.UNMASKED_RENDERER_WEBGL : gl.RENDERER)));
        gl?.getExtension('WEBGL_lose_context')?.loseContext();
        putBy('weak', JSON.stringify([now, Date.now() + 86_400_000]));
        if (now !== was) look();
      }, 4000);
    }
    return was;
  };
  /** What isn't given stays as it is. What was never chosen here is as it was in the old app. */
  const look = (theme = looks.theme, accent = looks.accent, drawing = looks.drawing, density = looks.density) => {
    Object.assign(looks, { theme, accent, drawing, density });
    putBy('look', JSON.stringify([theme, accent, drawing, density]));
    const root = document.documentElement;
    root.dataset.theme = theme || (matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark');
    root.dataset.accent = accent || 'ice';
    const draw = drawing || stored('nekous_effects') || 'auto';
    root.dataset.drawing = draw === 'auto' ? (weak() ? 'safe' : 'full') : draw;
    root.dataset.density = density || (stored('nekous_density') === 'irc' ? 'irc' : 'roomy');
    // A look of one's own that sets what is behind everything is light or dark by that.
    if (worn) {
      if (document.body) {
        const [red, green, blue] = getComputedStyle(document.body).backgroundColor.match(/[\d.]+/g).map(Number);
        putBy('lit', red * 0.3 + green * 0.59 + blue * 0.11 > 140 ? 'light' : 'dark');
      }
      root.dataset.theme = stored('lit') ?? root.dataset.theme;
    }
  };
  /** Puts on what themes.js has looked through, or takes it off. */
  const dress = (css) => {
    document.adoptedStyleSheets = document.adoptedStyleSheets.filter((sheet) => sheet !== worn);
    worn = null;
    putBy('worn', css || null);
    if (css) {
      worn = new CSSStyleSheet();
      worn.replaceSync(css);
      document.adoptedStyleSheets.push(worn);
    }
    look();
  };
  const undress = () => dress('');
  const themes = () => (window.purrlorThemes ? Promise.resolve() : script('themes.js')).then(() => window.purrlorThemes);
  /** The one kept with the app, where the browser didn't keep it. */
  const wear = (css) => {
    if (!worn && css) themes().then((themes) => dress(themes.clean(css).css), () => {});
  };
  /** For the settings: what there is to put on, and what is on. */
  function wardrobe(_, tell) {
    themes().then((themes) => tell({ looks: themes.list(), old: stored('nekous_custom_theme_css') ?? '' }), () => tell({ unfetched: true }));
    tell({ drawing: looks.drawing || stored('nekous_effects') || 'auto', safe: document.documentElement.dataset.drawing === 'safe' });
    return () => {};
  }
  /** Puts on what someone wrote, and says which rules were left out. */
  function putOn(css, tell) {
    themes().then((themes) => {
      const { css: clean, left } = themes.clean(css);
      dress(clean);
      tell({ left });
    }, () => tell({ unfetched: true }));
    return () => {};
  }
  try {
    look(...(JSON.parse(stored('look')) ?? []));
    if (stored('worn')) dress(stored('worn'));
  } catch {
    look();
  }
  const copy = (text) => navigator.clipboard?.writeText(text).then(() => true, () => false) ?? false;
  /** Hands a link on: in the system's own window on a phone, and as a copy anywhere else. */
  function handOn(about, tell) {
    const { url, title } = JSON.parse(about);
    const copied = async () => tell((await copy(url)) ? { copied: true } : { failed: true });
    if (!navigator.share || !matchMedia('(pointer: coarse)').matches) copied();
    // Closing that window again is no reason to copy it.
    else navigator.share({ url, title }).then(() => tell({ shared: true }), (error) => (error.name === 'AbortError' ? tell({ shared: true }) : copied()));
    return () => {};
  }
  let unsent = false;
  const hold = (now) => (unsent = now);
  addEventListener('beforeunload', (event) => unsent && event.preventDefault());

  // --- For the browser only: requests, passkeys and the saved copy -----------------------------------------
  // Looking around without an account: tour.js stands in for the server, until this tab is closed or they leave. Nothing
  // of it is saved, and what this browser has saved stays as it is.
  const session = (now) => {
    try {
      if (now !== undefined) now ? sessionStorage.setItem('tour', '1') : sessionStorage.removeItem('tour');
      return !!sessionStorage.getItem('tour');
    } catch {
      return false;
    }
  };
  const touring = session(/[?&](tour|demo)\b/.test(location.search) || undefined);
  /** Begins it, or ends it. */
  const lookAround = (on) => {
    session(on);
    location.assign('/');
  };
  let tour = null;
  const toured = (method, path) => (tour ??= script('tour.js').then(() => window.purrlorTour(() => lookAround(false)))).then((tour) => tour.call(method, path), () => lookAround(false)).then(JSON.stringify);

  let asked = null;
  async function call(method, path, body) {
    if (touring && path !== 'server') return toured(method, path);
    if (asked && path === 'auth/me') {
      const answer = asked;
      asked = null;
      return answer;
    }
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
  const files = () => touring ? Promise.reject(new Error('nothing is saved here')) : (database ??= new Promise((yes, no) => {
    const request = indexedDB.open('purrlor', 1);
    request.onupgradeneeded = () => request.result.createObjectStore(PIECES);
    request.onsuccess = () => yes(request.result);
    request.onerror = () => no(request.error);
  }));

  async function load() {
    if (touring) return new Uint8Array();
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

  /** Asks who is signed in while the program still comes. Only without a saved copy: with one the app doesn't ask. */
  async function early() {
    const size = await files().then((all) => done(all.transaction(PIECES).objectStore(PIECES).get('size'))).catch(() => 0);
    if (size) return;
    asked = call('GET', 'auth/me');
    // What someone sees who isn't signed in is in the part that others need later (later.js). This only warms the cache.
    if (JSON.parse(await asked).status === 401) fetch(new URL('later.wasm', from)).catch(() => {});
  }

  async function save(size, numbers, pieces, count) {
    if (touring) return true;
    const change = (await files()).transaction(PIECES, 'readwrite', { durability: 'relaxed' });
    const store = change.objectStore(PIECES);
    numbers.forEach((number, at) => store.put(pieces[at].buffer, number));
    store.delete(IDBKeyRange.bound(count, 1e9));
    store.put(size, 'size');
    // Without waiting for the answers: the page may be on its way out.
    change.commit?.();
    return new Promise((yes, no) => {
      change.oncomplete = () => yes(true);
      change.onabort = () => no(change.error);
    });
  }

  async function forget() {
    if (touring) return;
    const change = (await files()).transaction(PIECES, 'readwrite');
    change.objectStore(PIECES).clear();
    // Nor is the next one asked where to put what this one shared.
    unshare();
    await new Promise((yes) => (change.oncomplete = change.onabort = yes));
  }

  /** Only one tab writes the saved copy. True if it is this one; otherwise `tell` says when it becomes so. */
  function claim(_, tell) {
    const locks = navigator.locks;
    if (!locks || touring) {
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

  /** What the tabs of one browser tell each other. Nobody else hears it. */
  let others = null;
  function tabs(_, tell) {
    if (touring) return () => {};
    const channel = new BroadcastChannel('purrlor');
    channel.onmessage = (event) => tell(event.data);
    others = channel;
    return () => channel.close();
  }
  const tellTabs = (news) => others?.postMessage(news);

  /** Asks the browser not to clear this site's data when it wants room: a DM's keys are in it. */
  const persist = () => navigator.storage?.persist?.().catch(() => {});

  // --- Notifications ----------------------------------------------------------------------------------------
  // The browser's own. While the app is open the server tells it what to show; otherwise a push wakes the
  // service worker (sw.js). Whether this device shows any is the person's choice, kept here under their name.
  let watcher = null;
  let person = '';
  const chosen = () => {
    try {
      return localStorage.getItem('notify') === person;
    } catch {
      return false;
    }
  };
  const choose = (on) => {
    try {
      on ? localStorage.setItem('notify', person) : localStorage.removeItem('notify');
    } catch {}
  };
  const apple = () => /iPhone|iPad|iPod/.test(navigator.userAgent) || (navigator.platform === 'MacIntel' && navigator.maxTouchPoints > 1);
  const state = () => {
    if (apple() && !alone()) return 'install';
    if (!('Notification' in window)) return 'unsupported';
    if (Notification.permission === 'denied') return 'denied';
    return Notification.permission === 'granted' && chosen() ? 'on' : 'off';
  };
  const report = (more) => watcher?.({ state: state(), ...more });
  const worker = () => navigator.serviceWorker.register('/sw.js').then(() => navigator.serviceWorker.ready);
  const registered = async () => ('serviceWorker' in navigator ? navigator.serviceWorker.getRegistration() : undefined);

  /** Has the server push to this browser. Without push, notices still come while the app is open. */
  async function subscribe() {
    if (!('serviceWorker' in navigator) || !('PushManager' in window)) return;
    const registration = await worker();
    const { key } = await (await fetch('/api/v1/push/key')).json();
    const bytes = Uint8Array.from(atob(key.replaceAll('-', '+').replaceAll('_', '/')), (letter) => letter.charCodeAt(0));
    let subscription = await registration.pushManager.getSubscription();
    // Made for a key the server no longer has.
    const theirs = subscription?.options.applicationServerKey;
    if (theirs && String(new Uint8Array(theirs)) !== String(bytes)) {
      await subscription.unsubscribe();
      subscription = null;
    }
    subscription ??= await registration.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: bytes });
    const { endpoint, keys } = subscription.toJSON();
    const answer = await fetch('/api/v1/push/subscription', { method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ endpoint, p256dh: keys.p256dh, auth: keys.auth }) });
    if (!answer.ok) throw new Error(`the server answered ${answer.status}`);
  }
  // A push service that can't be reached is no reason to complain at every start.
  const resubscribe = () => subscribe().catch((error) => console.info('no push:', error.message));

  async function forgetNotices(keepChoice) {
    if (!keepChoice) choose(false);
    const registration = await registered();
    if (!registration) return;
    for (const notification of await registration.getNotifications()) notification.close();
    const subscription = await registration.pushManager?.getSubscription();
    if (!subscription) return;
    // Signed out, the server has dropped it already and says no.
    await fetch('/api/v1/push/subscription', { method: 'DELETE' }).catch(() => {});
    await subscription.unsubscribe();
  }

  /**
   * Whoever had the old app push to this browser still has the permission and its subscription, which leads nowhere
   * now. They go on here without being asked again, once.
   */
  async function fromOld() {
    const name = (person) => person.split(':')[0];
    if (stored('notify') || stored('old-notify') || !stored('nekous_user_id') || name(stored('nekous_user_id')) !== name(person) || Notification.permission !== 'granted') return;
    const had = await (await registered())?.pushManager?.getSubscription();
    putBy('old-notify', 'taken');
    if (!had) return;
    choose(true);
    report();
    await resubscribe();
  }

  function notices(who, tell) {
    person = who;
    watcher = tell;
    const heard = (event) => typeof event.data?.open === 'string' && tell({ open: event.data.open });
    // Someone may have changed what the site may do, in the browser's settings.
    const again = () => report();
    navigator.serviceWorker?.addEventListener('message', heard);
    addEventListener('focus', again);
    report();
    if (state() === 'on') resubscribe();
    else fromOld().catch((error) => console.info('notifications stay off:', error.message));
    return () => {
      navigator.serviceWorker?.removeEventListener('message', heard);
      removeEventListener('focus', again);
      if (watcher === tell) watcher = null;
    };
  }

  /** Called from the click itself: only then does a browser ask. */
  function turnNotices(on) {
    if (!on) {
      choose(false);
      report();
      return forgetNotices(true).catch((error) => console.info('push stays:', error.message));
    }
    Notification.requestPermission().then(async (answer) => {
      let failed = false;
      if (answer === 'granted') {
        choose(true);
        await subscribe().catch((error) => {
          failed = !!error.message.startsWith('the server');
          console.info('no push:', error.message);
        });
      }
      report({ failed });
    });
  }

  async function notify({ title, body, url, tag, quiet }) {
    const options = { body, tag, renotify: !quiet, silent: !!quiet, icon: '/icon-192.png', data: { url } };
    try {
      if ('serviceWorker' in navigator) return await (await worker()).showNotification(title, options);
      const shown = new Notification(title, options);
      shown.onclick = () => {
        window.focus();
        watcher?.({ open: url });
        shown.close();
      };
    } catch (error) {
      console.info('not shown:', error.message);
    }
  }

  async function unnotify(tags) {
    const registration = await registered();
    for (const notification of (await registration?.getNotifications()) ?? []) if (tags.includes(notification.tag)) notification.close();
  }

  // --- How Rust listens ------------------------------------------------------------------------------------
  /**
   * Puts things in order by dragging: whatever has `data-drag`, which says what it is, among others of that kind. A
   * channel can also go into a category. A finger has to rest on it first, since otherwise it scrolls. Alt with an
   * arrow key does the same one step at a time. With the id of an element, which has `data-sorts`, it is for what is
   * in there only. What has a handle is dragged by that.
   */
  const sort = (within, tell) => {
    let held = null, from = [0, 0], over = null, moving = false, wait = 0;
    const thing = (node, wanted = '[data-drag]') => {
      const item = node?.closest?.(wanted);
      return item && (item.closest('[data-sorts]')?.id ?? '') === within ? item : null;
    };
    const clear = () => {
      over?.removeAttribute('data-drop');
      over = null;
    };
    const begin = () => {
      moving = true;
      held.setAttribute('data-held', '');
      document.documentElement.setAttribute('data-moving', '');
    };
    const end = () => {
      clearTimeout(wait);
      clear();
      held?.removeAttribute('data-held');
      document.documentElement.removeAttribute('data-moving');
      held = null;
      moving = false;
    };
    const down = (event) => {
      if (event.button || held) return end();
      held = thing(event.target);
      const handle = event.target.closest?.('[data-handle]');
      if (held && !handle && held.querySelector('.grip')) held = null;
      from = [event.clientX, event.clientY];
      if (held && event.pointerType === 'touch') wait = setTimeout(begin, handle ? 0 : 450);
    };
    const move = (event) => {
      if (!held) return;
      if (!moving) {
        if (Math.hypot(event.clientX - from[0], event.clientY - from[1]) < 6) return;
        if (event.pointerType === 'touch') return end();
        begin();
      }
      clear();
      const list = held.closest('.builder-fields') ?? held.parentElement, edges = list.getBoundingClientRect();
      if (event.clientY < edges.top + 24) list.scrollTop -= 10;
      else if (event.clientY > edges.bottom - 24) list.scrollTop += 10;
      const kind = held.dataset.drag;
      const item = thing(document.elementFromPoint(event.clientX, event.clientY), within ? `[data-drag="${kind}"], [data-takes="${kind}"]` : undefined);
      if (!item || item === held) return;
      const into = (kind === 'channel' && item.dataset.drag === 'category') || item.dataset.takes === kind;
      if (!into && item.dataset.drag !== held.dataset.drag) return;
      const box = item.getBoundingClientRect();
      over = item;
      over.dataset.drop = into ? 'in' : event.clientY < box.top + box.height / 2 ? 'before' : 'after';
    };
    const swallow = (event) => {
      event.stopPropagation();
      event.preventDefault();
    };
    const up = () => {
      if (moving) {
        // Letting go isn't a click on it.
        addEventListener('click', swallow, { capture: true, once: true });
        setTimeout(() => removeEventListener('click', swallow, true));
        if (over) tell({ kind: held.dataset.drag, id: held.dataset.id, to: over.dataset.id, place: over.dataset.drop });
      }
      end();
    };
    const key = (event) => {
      if (event.key === 'Escape' && moving) return end();
      const item = event.altKey && (event.key === 'ArrowUp' || event.key === 'ArrowDown') && thing(event.target);
      if (!item || event.target.matches('select')) return;
      event.preventDefault();
      if (within) return tell({ kind: item.dataset.drag, id: item.dataset.id, on: event.key === 'ArrowDown' });
      const kind = item.dataset.drag, all = [...document.querySelectorAll(`[data-drag="${kind}"]`)];
      const next = all[all.indexOf(item) + (event.key === 'ArrowUp' ? -1 : 1)];
      if (!next) return;
      tell({ kind, id: item.dataset.id, to: next.dataset.id, place: event.key === 'ArrowUp' ? 'before' : 'after' });
      // It may have been taken out and put back in, which takes the focus.
      setTimeout(() => {
        const now = document.querySelector(`[data-drag="${kind}"][data-id="${item.dataset.id}"]`);
        if (now && !now.contains(document.activeElement)) (now.matches('button') ? now : now.querySelector('button'))?.focus();
      }, 150);
    };
    const still = (event) => moving && event.cancelable && event.preventDefault();
    const own = (event) => held && event.preventDefault();
    const on = [['pointerdown', down], ['pointermove', move], ['pointerup', up], ['pointercancel', end], ['keydown', key], ['dragstart', own], ['contextmenu', still]];
    for (const [what, how] of on) document.addEventListener(what, how);
    document.addEventListener('touchmove', still, { passive: false });
    return () => {
      end();
      for (const [what, how] of on) document.removeEventListener(what, how);
      document.removeEventListener('touchmove', still);
    };
  };

  /** All the emoji, drawn into an element once their file is there. */
  const emoji = (id, tell) => {
    let [over, end] = [false, null];
    (window.purrlorEmoji ? Promise.resolve() : script('emoji.js')).then(() => over || !by(id) || (end = window.purrlorEmoji(by(id), tell)), () => tell({ unfetched: true }));
    return () => {
      over = true;
      end?.();
    };
  };

  /**
   * A message swiped to the right is replied to. It follows the finger, which has to move mostly sideways and not begin
   * at the edge, where it means going back. `id` is the box that answers go into, and the messages are beside it.
   */
  const swipe = (id, tell) => {
    const place = by(id)?.parentElement;
    if (!place) return () => {};
    const [FAR, MOST] = [56, 80];
    let row = null, from = [0, 0], pull = 0, moving = false;
    const start = (event) => {
      const [touch] = event.touches;
      const on = event.target.closest('.row[id]');
      row = event.touches.length === 1 && touch.clientX > 24 && !on?.matches('.blocked') && !event.target.closest('pre, input, textarea, audio, video') ? on : null;
      from = [touch.clientX, touch.clientY];
      [pull, moving] = [0, false];
    };
    const move = (event) => {
      if (!row) return;
      const [x, y] = [event.touches[0].clientX - from[0], event.touches[0].clientY - from[1]];
      if (!moving) {
        if (Math.abs(x) < 10 && Math.abs(y) < 10) return;
        if (x <= 0 || Math.abs(y) * 1.5 > x || String(getSelection())) return (row = null);
        moving = true;
      }
      if (event.cancelable) event.preventDefault();
      const before = pull;
      pull = Math.max(0, Math.min(MOST, x));
      row.style.transition = 'none';
      row.style.translate = `${pull}px`;
      row.toggleAttribute('data-swiped', pull >= FAR);
      if (pull >= FAR && before < FAR) navigator.vibrate?.(8);
    };
    const end = (event) => {
      if (!row || !moving) return;
      row.style.transition = 'translate 0.18s ease';
      row.style.translate = '';
      row.removeAttribute('data-swiped');
      if (pull >= FAR && event.type === 'touchend') tell({ message: row.id.slice(2) });
      row = null;
    };
    const on = [['touchstart', start], ['touchmove', move], ['touchend', end], ['touchcancel', end]];
    for (const [what, how] of on) place.addEventListener(what, how, { passive: what !== 'touchmove' });
    return () => {
      for (const [what, how] of on) place.removeEventListener(what, how);
    };
  };

  // --- An installed app ---------------------------------------------------------------------------------------
  const alone = () => navigator.standalone === true || matchMedia('(display-mode: standalone)').matches;
  // The browser says once, and early, that it could install this. Our own button asks for it then.
  let offer = null;
  let installing = null;
  addEventListener('beforeinstallprompt', (event) => {
    event.preventDefault();
    offer = event;
    installing?.();
  });
  function installed(_, tell) {
    const ends = new AbortController();
    installing = () => tell({ how: alone() ? 'done' : offer ? 'ask' : apple() ? 'apple' : 'menu' });
    addEventListener('appinstalled', () => {
      offer = null;
      worker().catch(() => {});
      tell({ how: 'done' });
    }, { signal: ends.signal });
    // It takes what is shared into the installed app (sw.js).
    if (alone() && 'serviceWorker' in navigator) worker().catch((error) => console.info('no service worker:', error.message));
    installing();
    return () => {
      installing = null;
      ends.abort();
    };
  }
  async function install() {
    // It can be used once. The browser makes another if they didn't want to.
    const asked = offer;
    offer = null;
    await asked?.prompt().catch(() => {});
    installing?.();
  }
  /** The number on the icon. */
  const badge = (count) => void (count > 0 ? navigator.setAppBadge?.(count) : navigator.clearAppBadge?.())?.catch(() => {});

  // --- Sharing into the app -----------------------------------------------------------------------------------
  // The service worker put it into this cache. It waits there while someone signs in, but not for long.
  const SHARED = 'purrlor-shared';
  function takeShared(_, tell) {
    (async () => {
      if (!window.caches || !(await caches.has(SHARED))) return;
      const words = await (await (await caches.open(SHARED)).match('/share/words'))?.json();
      if (words && Date.now() - words.at < 3600_000) tell(words);
      else await caches.delete(SHARED);
    })().catch((error) => console.info('not shared:', error.message));
    return () => {};
  }
  const unshare = () => void window.caches?.delete(SHARED).catch(() => {});
  /** Android has its own (android.js). */
  const sharedFile = async (one) => {
    const kept = await (await caches.open(SHARED)).match(`/share/${one.id}`);
    if (!kept) throw new Error('the file is gone');
    return new File([await kept.blob()], one.name, { type: one.type });
  };

  /** Waits until the box is there and listens, then gives it the files, as if they were dropped on it. */
  async function give(form, files, tries = 50) {
    const box = document.getElementById(form);
    const data = new DataTransfer();
    files.forEach((file) => data.items.add(file));
    // Not bubbling, so only the box's own listener can say that it took them.
    const drop = new DragEvent('drop', { dataTransfer: data, cancelable: true });
    if (box && !box.dispatchEvent(drop)) return true;
    if (!tries) return false;
    await new Promise((yes) => setTimeout(yes, 100));
    return give(form, files, tries - 1);
  }

  async function sharePut({ form, field, text, files }) {
    for (let tries = 0; tries < 50 && !document.getElementById(field); tries++) await new Promise((yes) => setTimeout(yes, 100));
    try {
      if (files.length) await give(form, await Promise.all(files.map((one) => window.purrlor.sharedFile(one))));
    } catch (error) {
      console.warn('not shared:', error.message);
    }
    unshare();
    if (!text) return;
    // After the box has put its draft in.
    await new Promise((yes) => setTimeout(yes, 300));
    const box = document.getElementById(field);
    if (!box) return;
    box.setSelectionRange(box.value.length, box.value.length);
    insert(field, box.value && !box.value.endsWith('\n') ? `\n${text}` : text);
  }

  // --- Music ------------------------------------------------------------------------------------------------
  // What the keys, the lock screen and a headset are about: the music, or else a call (call.js).
  const KEYS = ['play', 'pause', 'previoustrack', 'nexttrack', 'stop', 'seekto'];
  const sessions = { music: null, call: null };
  function onKeys(who, what) {
    sessions[who] = what;
    const system = navigator.mediaSession;
    if (!system || typeof MediaMetadata === 'undefined') return;
    const now = sessions.music ?? sessions.call;
    system.metadata = now ? new MediaMetadata(now.about) : null;
    system.playbackState = now ? (now.paused ? 'paused' : 'playing') : 'none';
    for (const key of KEYS) {
      try {
        system.setActionHandler(key, now?.keys[key] ?? null);
      } catch {
        // One this browser doesn't know.
      }
    }
  }

  /** The <audio> that the music comes from: how it goes, and what the device's keys want. */
  function music(id, tell) {
    const sound = by(id);
    if (!sound) return () => {};
    const ends = new AbortController();
    let last = '';
    // An iPhone keeps the volume to itself: whatever is set, it says that it is 1.
    const [was, other] = [sound.volume, sound.volume === 1 ? 0.5 : 1];
    sound.volume = other;
    const fixed = sound.volume !== other;
    sound.volume = was;
    const say = () => {
      const now = { on: !sound.paused, at: Math.floor(sound.currentTime), long: Number.isFinite(sound.duration) ? Math.floor(sound.duration) : 0, loud: fixed ? null : Math.round(sound.volume * 100) };
      if (last !== (last = JSON.stringify(now))) tell(now);
      if (sessions.music && sessions.music.paused === now.on) onKeys('music', { ...sessions.music, paused: !now.on });
    };
    for (const what of ['play', 'pause', 'timeupdate', 'durationchange', 'volumechange', 'seeked']) sound.addEventListener(what, say, { signal: ends.signal });
    sound.addEventListener('ended', () => tell({ do: 'ended' }), { signal: ends.signal });
    sound.addEventListener('error', () => sound.getAttribute('src') && tell({ do: 'failed' }), { signal: ends.signal });
    sound.about = (about) => onKeys('music', {
      about, paused: sound.paused,
      keys: {
        play: () => tune('play'), pause: () => sound.pause(), seekto: ({ seekTime }) => tune('at', seekTime),
        previoustrack: () => tell({ do: 'back' }), nexttrack: () => tell({ do: 'next' }), stop: () => tell({ do: 'stop' }),
      },
    });
    return () => {
      ends.abort();
      onKeys('music', null);
    };
  }

  /** Does something to the music: play, pause, toggle, again from its start, at a second, loud from 0 to 100, about. */
  function tune(what, value) {
    const sound = by('music');
    if (!sound) return;
    const play = () => sound.play().catch((error) => console.info('music:', error?.name));
    if (what === 'play' || (what === 'toggle' && sound.paused)) play();
    else if (what === 'toggle' || what === 'pause') sound.pause();
    else if (what === 'loud') sound.volume = value / 100;
    else if (what === 'about') sound.about?.(value);
    else if (what === 'at') sound.currentTime = value;
    else if (what === 'again') {
      sound.currentTime = 0;
      play();
    }
  }

  const listeners = { caret, music, chosen: preview, installed, shared: takeShared, spot, zoom, emoji, swipe, sort, keep, feed, player, story, backstep, dialog, watch, claim, attach, notices, calls: heard, tile: ongoing('tile'), devices: ongoing('devices'), play: ongoing('play', lives), onair, hotkeys, press, wardrobe, putOn, playing: ongoing('playing', sharing), test: ongoing('test'), unlock, tabs, bring, crop, record, spoken, carrying, handOn };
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

  return { listen, stop, install, badge, sharePut, sharedFile, unshare, onKeys, tune, reports, oldChoices, recorded, speak, speakFrom, carry, unpick, cropped, bringPiece, bringFile, bringMoved, dropMoved, oldSession, oldTaken, isOld, upload, still, source, sound, ring, pauseStory, insert, complete, findEmoji, near, bottom, reach, show, focus, follow, enter, top: toTop, grow, fill, put, raise, go, back, title, look, wear, undress, copy, hold, call, lookAround, early, passkey, passkeys, load, save, forget, turnNotices, notify, unnotify, forgetNotices, voice, live, together, whole, download, pack, packed, saveText, tellTabs, persist, terms };
})();
