// The page's part of a call in the Linux app: it draws what src/call_linux/pictures.rs hands over.
window.purrlorCalls = () => {
  const places = new Map();
  let going = false;
  let number = 0;

  async function draw() {
    if (going) return;
    going = true;
    while (places.size) {
      if (document.hidden) {
        await new Promise((done) => document.addEventListener('visibilitychange', done, { once: true }));
        continue;
      }
      try {
        // Answered once there is something new.
        const all = await (await fetch(`/call/${number++}`, { cache: 'no-store' })).arrayBuffer();
        const read = new DataView(all);
        for (let at = 0; at < all.byteLength; ) {
          const name = read.getUint8(at);
          const id = new TextDecoder().decode(new Uint8Array(all, at + 1, name));
          const size = read.getUint32(at + 1 + name, true);
          const from = at + 5 + name;
          at = from + size;
          const place = places.get(id);
          if (!place) continue;
          const picture = await createImageBitmap(new Blob([new Uint8Array(all, from, size)], { type: 'image/jpeg' }));
          if (place.width !== picture.width || place.height !== picture.height) [place.width, place.height] = [picture.width, picture.height];
          // Drawn in memory, by saying it is read often: drawn by the graphics card, WebKitGTK crashes in NVIDIA's
          // driver when the window closes. It costs no more.
          (place.on ??= place.getContext('2d', { alpha: false, willReadFrequently: true })).drawImage(picture, 0, 0);
          picture.close();
        }
      } catch (error) {
        console.info('no picture:', error?.message);
        await new Promise((done) => setTimeout(done, 250));
      }
      await new Promise(requestAnimationFrame);
    }
    going = false;
  }

  return {
    /** Says how many pixels the place has, so that no more than those are sent. */
    tile(id, tell) {
      const place = document.getElementById(id);
      if (!place) return () => {};
      places.set(id, place);
      const size = new ResizeObserver(() => tell({ width: Math.round(place.clientWidth * devicePixelRatio), height: Math.round(place.clientHeight * devicePixelRatio) }));
      size.observe(place);
      draw();
      return () => {
        size.disconnect();
        places.delete(id);
      };
    },
    leave() {},
  };
};
