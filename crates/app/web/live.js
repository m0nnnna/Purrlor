// Live streams: playing one (with hls.js, fetched when someone first does), and streaming from this browser (WHIP).
// The browser fetches this when it is first needed, and the desktop app has it in its page. page.js calls it.
window.purrlorLive = ({ by, script, start, give, tell: news }) => {
  // --- Watching --------------------------------------------------------------------------------------------
  const players = new Map();
  let library = null;
  const hlsjs = () => (window.Hls ? Promise.resolve() : (library ??= script('hls.min.js').catch((error) => {
    library = null;
    throw error;
  })));

  /** Plays one stream in a <video>. Rust says which address, and decides what to do when it doesn't work. */
  function play(about, tell) {
    const { id, muted } = JSON.parse(about);
    const video = by(id);
    if (!video) return () => {};
    video.muted = muted;
    let [hls, direct, over, behind, run, recoveries] = [null, false, false, false, 0, 0];
    // Whether it has played since it got its address, and whether they paused it: then it waits for them, also
    // when it has to be started again.
    let [played, paused] = [false, false];
    /** For someone who only listens: the address of the sound alone, where the stream has it apart from the picture.
     *  A stream without any says so. */
    const soundOf = async (url) => {
      const list = await fetch(url).then((answer) => (answer.ok ? answer.text() : Promise.reject(answer.status)));
      const tracks = list.match(/^#EXT-X-MEDIA:.*$/gm)?.filter((line) => /TYPE=AUDIO/.test(line)) ?? [];
      const apart = tracks.map((line) => /URI="([^"]+)"/.exec(line)?.[1]).find(Boolean);
      if (!apart && !tracks.length && !/mp4a|opus|ac-3/i.test(list)) tell({ silent: true });
      return apart ? new URL(apart, new URL(url, location.href)).href : url;
    };
    /** Keeps the last picture, so that it doesn't go black when the player is started again. */
    const still = () => {
      if (!video.videoWidth) return;
      try {
        const canvas = Object.assign(document.createElement('canvas'), { width: video.videoWidth, height: video.videoHeight });
        canvas.getContext('2d').drawImage(video, 0, 0);
        video.poster = canvas.toDataURL('image/jpeg', 0.8);
      } catch {}
    };
    const drop = () => {
      still();
      if (played && !video.ended) paused = video.paused;
      played = false;
      hls?.destroy();
      hls = null;
      if (direct) {
        direct = false;
        video.removeAttribute('src');
        video.load();
      }
    };
    const go = () => paused || start(video, () => tell({ muted: true }));
    const codec = () => {
      drop();
      tell({ codec: true });
    };
    const source = async (url, listening) => {
      const mine = ++run;
      try {
        await hlsjs();
        if (listening) url = await soundOf(url);
      } catch (error) {
        return mine === run && !over && tell({ stuck: Number.isInteger(error) ? error : 0 });
      }
      if (mine !== run || over) return;
      drop();
      recoveries = 0;
      const Hls = window.Hls;
      if (Hls.isSupported()) {
        // No worker: the page's policy allows none from a blob.
        hls = new Hls({ enableWorker: false, lowLatencyMode: true, maxLiveSyncPlaybackRate: 1.5, backBufferLength: 30 });
        const made = hls;
        made.on(Hls.Events.ERROR, (_, error) => {
          if (made !== hls) return;
          if (['manifestIncompatibleCodecsError', 'bufferAddCodecError', 'bufferIncompatibleCodecsError'].includes(error.details)) return codec();
          if (!error.fatal) return;
          if (error.type === Hls.ErrorTypes.MEDIA_ERROR) return ++recoveries > 2 ? codec() : made.recoverMediaError();
          // The last picture stays while Rust thinks about it.
          made.stopLoad();
          tell({ stuck: error.response?.code ?? 0 });
        });
        made.on(Hls.Events.MANIFEST_PARSED, go);
        made.loadSource(url);
        made.attachMedia(video);
      } else if (video.canPlayType('application/vnd.apple.mpegurl')) {
        // No Media Source at all, as on older iPhones: the element plays it itself.
        direct = true;
        video.src = url;
        go();
      } else codec();
    };
    const failed = () => {
      if (!direct || !video.error) return;
      if (video.error.code === 3) codec();
      else tell({ stuck: 0 });
    };
    const playing = () => {
      [played, paused] = [true, false];
      tell({ playing: true });
    };
    const sounds = () => !video.muted && tell({ muted: false });
    /** How far behind the newest, in seconds. */
    const lag = () => {
      if (hls) return hls.liveSyncPosition ? hls.liveSyncPosition - video.currentTime : 0;
      const end = video.seekable.length ? video.seekable.end(video.seekable.length - 1) : 0;
      return direct && end ? end - video.currentTime - 3 : 0;
    };
    const look = setInterval(() => {
      const now = (hls !== null || direct) && video.readyState >= 2 && (video.paused || lag() > 4);
      if (now !== behind) tell({ behind: (behind = now) });
    }, 500);
    const newest = () => {
      if (hls?.liveSyncPosition) video.currentTime = hls.liveSyncPosition;
      else if (direct && video.seekable.length) video.currentTime = video.seekable.end(video.seekable.length - 1) - 3;
      paused = false;
      go();
    };
    // Space plays and pauses, as in the other player, and only once.
    const keys = (event) => {
      if (event.target !== video || event.key !== ' ' || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
      event.preventDefault();
      event.stopPropagation();
      if (event.type === 'keyup' || event.repeat) return;
      if (video.paused) {
        paused = false;
        go();
      } else video.pause();
    };
    for (const what of ['keydown', 'keyup']) addEventListener(what, keys, true);
    video.addEventListener('playing', playing);
    video.addEventListener('volumechange', sounds);
    video.addEventListener('error', failed);
    players.set(id, {
      source,
      newest,
      // The streamer is away: stop asking, and leave the last picture.
      hold: () => {
        run++;
        hls?.stopLoad();
      },
    });
    if (!matchMedia('(hover: none)').matches) video.focus({ preventScroll: true });
    tell({ ready: true });
    return () => {
      over = true;
      players.delete(id);
      clearInterval(look);
      for (const what of ['keydown', 'keyup']) removeEventListener(what, keys, true);
      video.removeEventListener('playing', playing);
      video.removeEventListener('volumechange', sounds);
      video.removeEventListener('error', failed);
      hls?.destroy();
      hls = null;
      video.pause();
      video.removeAttribute('src');
      video.load();
    };
  }
  /** One of the things a player does: `source`, `hold`, `newest`. */
  const player = (what, id, ...about) => players.get(id)?.[what](...about);

  // --- Streaming from this browser -------------------------------------------------------------------------
  /** How long a broken connection is tried for: the server gives the stream two minutes. */
  const GIVE_UP = 115_000;
  let generation = 0;
  let own = null;

  const SCREEN = { video: { width: { max: 1280 }, height: { max: 720 }, frameRate: { max: 30 } }, audio: true };
  /** How often it is said how the picture goes, in milliseconds. */
  const HEALTH = 2000;

  /** Stops everything, whatever stage it is at: every camera and microphone track, and the connection. */
  function stop() {
    generation++;
    const it = own;
    own = null;
    if (!it) return;
    clearTimeout(it.retry);
    clearTimeout(it.patience);
    clearInterval(it.looks);
    hang(it);
    for (const stream of it.streams) for (const track of stream.getTracks()) track.stop();
    it.media?.getTracks().forEach((track) => track.stop());
    it.context?.close().catch(() => {});
    removeEventListener('beforeunload', warn);
    removeEventListener('pagehide', stop);
  }
  const warn = (event) => own?.on && event.preventDefault();

  /** Lets go of the connection, and tells the server. */
  function hang(it) {
    const { peer, session, bearer } = it;
    it.peer = it.session = null;
    if (peer) peer.onconnectionstatechange = null;
    peer?.close();
    if (session) fetch(session, { method: 'DELETE', headers: { authorization: `Bearer ${bearer}` }, keepalive: true }).catch(() => {});
  }

  /** Asks for the camera or the screen, only now that someone chose it. */
  async function capture({ screen, mic, camera }) {
    stop();
    const mine = generation;
    const it = (own = { streams: [], screen, on: false, media: null, context: null });
    addEventListener('pagehide', stop);
    const gone = () => mine !== generation;
    const keep = (stream) => {
      if (gone()) stream.getTracks().forEach((track) => track.stop());
      else it.streams.push(stream);
      return stream;
    };
    let what = screen ? 'screen' : 'camera';
    try {
      const picture = { width: { ideal: 1280 }, height: { ideal: 720 }, frameRate: { ideal: 30, max: 30 } };
      let shown;
      let voice = null;
      if (screen) {
        // The screen first: asking for it only counts right after a click.
        shown = keep(await navigator.mediaDevices.getDisplayMedia(SCREEN));
        if (mic && !gone()) {
          what = 'mic';
          voice = keep(await navigator.mediaDevices.getUserMedia({ audio: true }));
        }
      } else {
        shown = keep(await navigator.mediaDevices.getUserMedia({ video: camera ? { ...picture, deviceId: { exact: camera } } : picture, audio: mic }));
        voice = mic ? shown : null;
      }
      if (gone()) return;
      const video = shown.getVideoTracks()[0];
      const spoken = voice?.getAudioTracks()[0] ?? null;
      // The server passes on one sound: the screen's and the microphone go together. It is there without either too, or
      // a screen with sound couldn't take the place of one without, nor the microphone be turned on later.
      it.context = new AudioContext();
      it.into = it.context.createMediaStreamDestination();
      speaks(it, spoken);
      if (screen) hears(it, shown.getAudioTracks()[0]);
      it.media = new MediaStream([video, it.into.stream.getAudioTracks()[0]]);
      // "Stop sharing" in the browser's own bar, or a camera that is pulled out.
      video.onended = () => ended(mine, screen ? 'screen' : 'camera');
      const cameras = screen ? [] : (await navigator.mediaDevices.enumerateDevices()).filter((one) => one.kind === 'videoinput').map((one, at) => ({ id: one.deviceId, name: one.label || `Camera ${at + 1}` }));
      if (gone()) return;
      news({ captured: { screen, mic: !!spoken, sound: !!it.heard, camera: video.getSettings().deviceId ?? '', cameras } });
    } catch (error) {
      if (gone()) return;
      console.info(`no ${what}:`, error.name);
      stop();
      news({ no: what, why: error.name });
    }
  }
  function speaks(it, track) {
    it.spoken = track;
    if (track) it.context.createMediaStreamSource(new MediaStream([track])).connect(it.into);
  }
  /** Has this be the screen's sound, in place of what was. */
  function hears(it, track) {
    it.heard?.from.disconnect();
    it.heard?.track.stop();
    it.heard = null;
    if (!track) return;
    track.enabled = it.loud ?? true;
    const from = it.context.createMediaStreamSource(new MediaStream([track]));
    from.connect(it.into);
    it.heard = { track, from };
  }
  function ended(mine, why) {
    if (mine !== generation) return;
    const on = own?.on;
    stop();
    news({ over: why, on: !!on });
  }

  /** Shows what is being sent in a <video>. */
  function show(id) {
    const video = by(id);
    if (!video || !own?.media) return;
    video.muted = true;
    video.srcObject = own.media;
    video.play()?.catch(() => {});
  }

  async function connect(it) {
    const mine = generation;
    const peer = (it.peer = new RTCPeerConnection());
    const stale = () => mine !== generation || it.peer !== peer;
    for (const track of it.media.getTracks()) peer.addTransceiver(track, { direction: 'sendonly', streams: [it.media] });
    const video = peer.getTransceivers().find((one) => one.sender.track.kind === 'video');
    const known = RTCRtpSender.getCapabilities('video')?.codecs ?? [];
    // H.264 plays everywhere.
    const wanted = ['video/H264', 'video/VP9'].map((kind) => known.filter((codec) => codec.mimeType === kind)).find((some) => some.length);
    if (wanted) video.setCodecPreferences(wanted);
    await peer.setLocalDescription();
    await new Promise((done) => {
      const late = setTimeout(done, 3000);
      const look = () => peer.iceGatheringState === 'complete' && (clearTimeout(late), done());
      peer.onicegatheringstatechange = look;
      look();
    });
    if (stale()) return;
    const answer = await fetch(it.whip, { method: 'POST', headers: { 'content-type': 'application/sdp', authorization: `Bearer ${it.bearer}` }, body: peer.localDescription.sdp, signal: AbortSignal.timeout(10_000) });
    if (answer.status !== 201) throw Object.assign(new Error(`the server answered ${answer.status}`), { status: answer.status });
    const there = answer.headers.get('location');
    const session = there && new URL(there, it.whip).href;
    const sdp = await answer.text();
    if (stale()) {
      if (session) fetch(session, { method: 'DELETE', headers: { authorization: `Bearer ${it.bearer}` }, keepalive: true }).catch(() => {});
      return;
    }
    it.session = session;
    await peer.setRemoteDescription({ type: 'answer', sdp });
    const parameters = video.sender.getParameters();
    if (parameters.encodings?.length) {
      parameters.encodings[0].maxBitrate = it.most;
      parameters.degradationPreference = 'maintain-framerate';
      video.sender.setParameters(parameters).catch(() => {});
    }
    peer.onconnectionstatechange = () => {
      if (stale()) return;
      clearTimeout(it.patience);
      const state = peer.connectionState;
      if (state === 'connected') {
        it.broke = 0;
        it.tries = 0;
        news({ state: 'on' });
      } else if (state === 'failed' || state === 'closed') broken(it);
      // It may come back by itself.
      else if (state === 'disconnected') it.patience = setTimeout(() => !stale() && broken(it), 4000);
    };
    // One that never gets there is broken too.
    it.patience = setTimeout(() => !stale() && peer.connectionState !== 'connected' && broken(it), 12_000);
  }

  function broken(it) {
    if (own !== it) return;
    it.broke ||= Date.now();
    clearTimeout(it.patience);
    clearTimeout(it.retry);
    hang(it);
    if (Date.now() - it.broke > GIVE_UP) {
      const on = it.on;
      stop();
      return news({ over: 'lost', on });
    }
    news({ state: 'again' });
    it.retry = setTimeout(() => {
      if (own !== it) return;
      connect(it).catch((error) => {
        console.info('not yet:', error.message);
        broken(it);
      });
    }, Math.min(16_000, 1000 * 2 ** it.tries++));
  }

  /** Goes live with what was captured. */
  function send({ whip, bearer, kbps }) {
    const it = own;
    if (!it?.media || it.on) return;
    // Well inside what the server takes.
    Object.assign(it, { whip, bearer, on: true, broke: 0, tries: 0, most: Math.min(2_500_000, kbps * 1000 * 0.6) });
    addEventListener('beforeunload', warn);
    it.looks = setInterval(() => look(it), HEALTH);
    connect(it).catch((error) => {
      if (own !== it) return;
      console.info('not live:', error.message);
      hang(it);
      clearInterval(it.looks);
      it.on = false;
      removeEventListener('beforeunload', warn);
      news({ failed: error.status ?? 0 });
    });
  }

  /** Asked for only when it is first turned on. */
  async function mic(on) {
    const it = own;
    if (!it?.media) return;
    it.talks = on;
    if (it.spoken) return void (it.spoken.enabled = on);
    if (!on || it.asks) return;
    const mine = generation;
    it.asks = true;
    try {
      const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
      if (mine !== generation) return stream.getTracks().forEach((track) => track.stop());
      it.streams.push(stream);
      speaks(it, stream.getAudioTracks()[0]);
      it.spoken.enabled = it.talks;
    } catch (error) {
      console.info('no mic:', error.name);
      if (mine === generation) news({ no: 'mic', why: error.name, mic: false });
    } finally {
      it.asks = false;
    }
  }
  const sound = (on) => {
    if (!own) return;
    own.loud = on;
    if (own.heard) own.heard.track.enabled = on;
  };
  /** Says how large the picture is that goes out, how many there are a second, and what that takes. */
  async function look(it) {
    const peer = it.peer;
    if (peer?.connectionState !== 'connected') {
      it.sent = null;
      return news({ health: null });
    }
    const all = [...(await peer.getStats()).values()].filter((one) => one.type === 'outbound-rtp');
    if (own !== it || it.peer !== peer) return;
    const picture = all.find((one) => one.kind === 'video');
    const now = { at: performance.now(), bytes: all.reduce((sum, one) => sum + (one.bytesSent ?? 0), 0) };
    const before = it.sent;
    it.sent = now;
    if (!before) return;
    news({ health: { wide: picture?.frameWidth ?? 0, high: picture?.frameHeight ?? 0, rate: Math.round(picture?.framesPerSecond ?? 0), kbps: Math.round(((now.bytes - before.bytes) * 8) / Math.max(now.at - before.at, 1)) } });
  }
  /** Has the picture of this stream take the place of the one that is sent, also while live. False if it is over. */
  async function swap(it, mine, stream, what) {
    if (mine !== generation) {
      stream.getTracks().forEach((track) => track.stop());
      return false;
    }
    // First of all, so that whatever ends the stream meanwhile stops this one too.
    it.streams.push(stream);
    const [next] = stream.getVideoTracks();
    const [old] = it.media.getVideoTracks();
    await it.peer?.getSenders().find((sender) => sender.track?.kind === 'video')?.replaceTrack(next);
    if (mine !== generation) return false;
    old.onended = null;
    old.stop();
    it.media.removeTrack(old);
    it.media.addTrack(next);
    next.onended = () => ended(mine, what);
    return true;
  }
  /** Another camera. */
  async function camera(id) {
    const it = own;
    if (!it?.media || it.screen) return;
    const mine = generation;
    try {
      await swap(it, mine, await navigator.mediaDevices.getUserMedia({ video: { deviceId: { exact: id }, width: { ideal: 1280 }, height: { ideal: 720 }, frameRate: { ideal: 30, max: 30 } } }), 'camera');
    } catch (error) {
      console.info('no other camera:', error.name);
      if (mine === generation) news({ no: 'camera', why: error.name, camera: it.media.getVideoTracks()[0]?.getSettings().deviceId ?? '' });
    }
  }
  /** Another screen or window, with its sound. */
  async function screen() {
    const it = own;
    if (!it?.media || !it.screen) return;
    const mine = generation;
    try {
      const stream = await navigator.mediaDevices.getDisplayMedia(SCREEN);
      if (!(await swap(it, mine, stream, 'screen'))) return;
      hears(it, stream.getAudioTracks()[0]);
      news({ sound: !!it.heard });
    } catch (error) {
      console.info('no other screen:', error.name);
      // Whoever changed their mind knows.
      if (mine === generation && error.name !== 'NotAllowedError') news({ no: 'screen', why: error.name });
    }
  }

  /** Hands a picture of what is being sent to what uploads for this element: 640 by 360, filled. */
  async function frame(id) {
    const track = own?.on && own.media?.getVideoTracks()[0];
    if (!track) return;
    const video = Object.assign(document.createElement('video'), { muted: true, playsInline: true, srcObject: new MediaStream([track]) });
    try {
      await video.play();
      if (!video.videoWidth) return;
      const canvas = Object.assign(document.createElement('canvas'), { width: 640, height: 360 });
      const scale = Math.max(640 / video.videoWidth, 360 / video.videoHeight);
      const [width, height] = [video.videoWidth * scale, video.videoHeight * scale];
      canvas.getContext('2d').drawImage(video, (640 - width) / 2, (360 - height) / 2, width, height);
      const blob = await new Promise((done) => canvas.toBlob(done, 'image/jpeg', 0.75));
      if (blob && own?.on) give(id, new File([blob], 'stream.jpg', { type: 'image/jpeg' }));
    } catch (error) {
      // The next one may do.
      console.info('no picture of the stream:', error.name);
    } finally {
      video.pause();
      video.srcObject = null;
    }
  }

  return { play, player, capture, show, frame, send, mic, sound, camera, screen, stop };
};
