// The Android app's page, after page.js: the way to the app's Java (crates/deploy/android) and what only Android
// needs of the page. See src/android.rs.
(() => {
  // There only for the app's own page: no frame of another site can reach it.
  const native = window.purrlorNative;
  let hear = null;
  const waiting = [];
  if (native) native.onmessage = (event) => {
    const news = JSON.parse(event.data);
    hear ? hear(news) : waiting.push(news);
  };
  const say = (what) => native?.postMessage(JSON.stringify(what));
  purrlor.android = say;

  // Rust listens to the app like to anything else in the page. Its numbers begin at 1.
  const { listen, stop, look } = purrlor;
  purrlor.listen = (what, about, tell) => {
    if (what !== 'android') return listen(what, about, tell);
    hear = (news) => tell(JSON.stringify(news));
    say({ do: 'ready' });
    waiting.splice(0).forEach(hear);
    return 0;
  };
  purrlor.stop = (number) => (number === 0 ? (hear = null) : stop(number));

  // The status bar takes the colour that lies under it.
  const bars = () => {
    const root = document.documentElement;
    const colour = getComputedStyle(root).getPropertyValue('--side').trim();
    if (colour) say({ do: 'bars', light: root.dataset.theme === 'light', colour });
  };
  purrlor.look = (...about) => {
    look(...about);
    bars();
  };
  addEventListener('DOMContentLoaded', bars);

  // A WebView saves nothing by itself. A link to be saved goes to the phone's Downloads.
  addEventListener('click', (event) => {
    const link = event.target.closest?.('a[download]');
    if (!link || !/^https?:/.test(link.href)) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    say({ do: 'download', url: link.href, name: link.getAttribute('download') || new URL(link.href).searchParams.get('name') || '' });
  }, true);

  /** The back button or gesture: closes what is on top. False if nothing is, and then the app goes back. */
  window.purrlorBack = () => {
    const popover = [...document.querySelectorAll('[popover]:popover-open')].pop();
    // Notes of what happened are popovers too, and nobody opened those.
    if (popover && !popover.matches('.notes')) {
      popover.hidePopover();
      return true;
    }
    const open = [...document.querySelectorAll('dialog[open]')];
    const top = open.find((one) => one.contains(document.activeElement)) ?? open.pop();
    if (top) {
      top.dispatchEvent(new Event('cancel', { cancelable: true }));
      return true;
    }
    const members = document.querySelector('.members > header .plain');
    if (members && matchMedia('(max-width: 1000px)').matches) {
      members.click();
      return true;
    }
    return false;
  };

  // --- Sharing into the app ----------------------------------------------------------------------------------
  const PIECE = 4 * 1024 * 1024;
  async function fetched(one) {
    const pieces = [];
    for (let at = 0; at < one.size; at += PIECE) {
      const answer = await fetch(`/shared/${one.id}?at=${at}`);
      if (!answer.ok) throw new Error('the file is gone');
      pieces.push(await answer.blob());
    }
    return new File(pieces, one.name, { type: one.type });
  }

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

  purrlor.sharePut = async ({ form, field, text, files }) => {
    for (let tries = 0; tries < 50 && !document.getElementById(field); tries++) await new Promise((yes) => setTimeout(yes, 100));
    try {
      if (files.length) await give(form, await Promise.all(files.map(fetched)));
    } catch (error) {
      console.warn('not shared:', error.message);
    }
    if (!text) return;
    // After the box has put its draft in.
    await new Promise((yes) => setTimeout(yes, 300));
    const box = document.getElementById(field);
    if (!box) return;
    box.setSelectionRange(box.value.length, box.value.length);
    purrlor.insert(field, box.value && !box.value.endsWith('\n') ? `\n${text}` : text);
  };
})();
