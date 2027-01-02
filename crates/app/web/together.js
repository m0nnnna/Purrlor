// What a call watches or listens to together: a YouTube player or a plain file, kept where src/together.rs says.
// Fetched when a call first has something. The sound and picture come straight from where the link leads.
window.purrlorTogether = ({ by }) => {
  const TUBE = 'https://www.youtube-nocookie.com';
  /** Players by the element they are in. Each takes `{ playing, at, loud, deaf }`. */
  const players = new Map();

  /** YouTube's player, by the messages its own script would send: that script would run with all the app may do. */
  function tube(box, { tube: id, at }, tell) {
    const frame = document.createElement('iframe');
    const about = new URLSearchParams({ enablejsapi: 1, autoplay: 1, controls: 0, disablekb: 1, playsinline: 1, rel: 0, start: Math.floor(at), origin: location.origin });
    Object.assign(frame, { src: `${TUBE}/embed/${encodeURIComponent(id)}?${about}`, title: 'YouTube', allow: 'autoplay; encrypted-media; picture-in-picture', referrerPolicy: 'strict-origin-when-cross-origin' });
    frame.sandbox.add('allow-scripts', 'allow-same-origin', 'allow-popups', 'allow-popups-to-escape-sandbox', 'allow-presentation');
    const say = (what) => frame.contentWindow?.postMessage(JSON.stringify({ id: 1, channel: 'widget', ...what }), TUBE);
    const go = (func, ...args) => say({ event: 'command', func, args });
    let [there, state, place, long, title, heard] = [false, -1, 0, 0, '', 0];
    const now = () => place + (state === 1 ? (performance.now() - heard) / 1000 : 0);
    const news = ({ source, origin, data }) => {
      if (source !== frame.contentWindow || origin !== TUBE || typeof data !== 'string') return;
      let said;
      try {
        said = JSON.parse(data);
      } catch {
        return;
      }
      if (said.event === 'onError') return tell({ broken: true });
      if (!there) {
        there = true;
        tell({ ready: true });
      }
      const info = said.info;
      if (!info || typeof info !== 'object') return;
      if (Number.isFinite(info.playerState)) [place, heard, state] = [now(), performance.now(), info.playerState];
      if (Number.isFinite(info.currentTime)) [place, heard] = [info.currentTime, performance.now()];
      if (Number.isFinite(info.duration)) long = info.duration;
      if (typeof info.videoData?.title === 'string') title = info.videoData.title;
    };
    addEventListener('message', news);
    // It only starts to tell once it is asked, and doesn't say when it can be.
    const asking = setInterval(() => (there ? clearInterval(asking) : say({ event: 'listening' })), 250);
    box.replaceChildren(frame);
    return {
      to({ playing, at, loud, deaf }) {
        go('setVolume', Math.round(loud * 100));
        go(deaf ? 'mute' : 'unMute');
        if (Math.abs(now() - at) > 1.5) go('seekTo', at, true);
        go(playing ? 'playVideo' : 'pauseVideo');
      },
      // 1 is playing, 3 loading, 0 over.
      look: () => ({ at: now(), long, title, going: state === 1 || state === 3, over: state === 0 }),
      end() {
        clearInterval(asking);
        removeEventListener('message', news);
      },
    };
  }

  function plain(box, { link, listen }, tell) {
    const media = document.createElement(listen ? 'audio' : 'video');
    Object.assign(media, { src: link, preload: 'auto', playsInline: true });
    media.onerror = () => tell({ broken: true });
    media.onloadedmetadata = () => tell({ ready: true });
    box.replaceChildren(media);
    return {
      to({ playing, at, loud, deaf }) {
        Object.assign(media, { volume: loud, muted: deaf });
        const to = Math.min(at, media.duration || at);
        if (Math.abs(media.currentTime - to) > 1.5) media.currentTime = to;
        if (!playing) media.pause();
        else if (to < (media.duration || Infinity)) media.play().catch(() => {});
      },
      look: () => ({ at: media.currentTime, long: Number.isFinite(media.duration) ? media.duration : 0, title: '', going: !media.paused, over: media.ended }),
      end: () => media.pause(),
    };
  }

  return {
    /** `about` is `{ id, link, tube?, listen, at }`. Tells `ready`, `broken`, and every half second how it goes. */
    playing(about, tell) {
      const what = JSON.parse(about);
      const box = by(what.id);
      if (!box) return () => {};
      const player = (what.tube ? tube : plain)(box, what, tell);
      players.set(what.id, player);
      const often = setInterval(() => tell({ going: player.look() }), 500);
      return () => {
        clearInterval(often);
        player.end();
        players.delete(what.id);
        box.replaceChildren();
      };
    },
    set: (id, want) => players.get(id)?.to(want),
  };
};
