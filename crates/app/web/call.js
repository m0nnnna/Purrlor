// Calls in a browser, and in Windows' web view, with LiveKit's kit (livekit/, fetched when someone first joins).
// Rust says what to do and draws the call from what this tells it: src/call.rs has the words both use. The Linux
// app's web view has no calls of its own, so there src/call_linux.rs does the same work.
window.purrlorCalls = ({ script, tell }) => {
  /** The call there is: `{ id, channel, address, room, chosen }`. Everything late checks that it is still this one. */
  let now = null;
  let lk = null;
  const tiles = new Map();
  let deaf = false;
  /** How loud each person is here, from 0 to 1, and the sound of the screen they share. */
  let [volumes, screens] = [{}, {}];

  const kit = async () => {
    if (!window.LivekitClient) await script('livekit-client.js');
    lk = window.LivekitClient;
  };
  const people = (room) => [room.localParticipant, ...room.remoteParticipants.values()];

  // --- What Rust hears -------------------------------------------------------------------------------------
  let said = '';
  let soon = 0;
  function report() {
    soon = 0;
    if (!now?.room) return;
    const { id, room } = now;
    const me = room.localParticipant;
    const state = { connected: 'on', reconnecting: 'again', signalReconnecting: 'again' }[room.state] ?? 'joining';
    const weak = (person) => person.connectionQuality === 'poor' || person.connectionQuality === 'lost';
    const news = {
      call: id,
      live: {
        state, mic: me.isMicrophoneEnabled, camera: me.isCameraEnabled, screen: me.isScreenShareEnabled, silent: !room.canPlaybackAudio, shares: !!navigator.mediaDevices?.getDisplayMedia,
        people: people(room).map((one) => ({ id: one.identity, speaking: one.isSpeaking && one.isMicrophoneEnabled, muted: !one.isMicrophoneEnabled, camera: one.isCameraEnabled, screen: one.isScreenShareEnabled, sound: !!one.getTrackPublication('screen_share_audio'), weak: weak(one) })),
      },
    };
    const text = JSON.stringify(news);
    if (text !== said) tell(news);
    said = text;
  }
  const changed = () => (soon ||= setTimeout(report, 30));

  /** Why something of theirs couldn't be used, in the few words Rust has for it. */
  const cause = (error) => ({ NotAllowedError: 'denied', SecurityError: 'denied', NotFoundError: 'none', OverconstrainedError: 'none', NotReadableError: 'busy', AbortError: 'busy' })[error?.name] ?? 'failed';
  const no = (what, error) => {
    console.info(`no ${what}:`, error?.name, error?.message);
    tell({ call: now?.id, no: what, why: cause(error) });
  };

  // --- Pictures and sound ----------------------------------------------------------------------------------
  /** Puts each picture into the element Rust drew for it. */
  function hang() {
    for (const [element, tile] of tiles) {
      const person = now?.room && people(now.room).find((one) => one.identity === tile.who);
      const shown = person?.getTrackPublication(tile.what);
      const track = shown && !shown.isMuted ? shown.videoTrack : undefined;
      if (track === tile.track) continue;
      tile.track?.detach(element);
      if ((tile.track = track)) track.attach(element);
      else element.srcObject = null;
    }
    if (!apart) return;
    const track = now?.room?.remoteParticipants.get(apart.who)?.getTrackPublication('screen_share')?.videoTrack;
    if (track === apart.track) return;
    unlook();
    // They stopped, or the call is over.
    if (!track) return closeWindow();
    apart.track = track;
    apart.video.srcObject = new MediaStream([track.mediaStreamTrack]);
    track.observeElementInfo(apart.info);
  }
  function tile(id) {
    const element = document.getElementById(id);
    if (!element) return () => {};
    tiles.set(element, { who: element.dataset.who, what: element.dataset.what });
    hang();
    return () => {
      tiles.get(element)?.track?.detach(element);
      tiles.delete(element);
    };
  }

  /** Everyone's sound: how loud each one is here, and nothing at all while deafened. */
  function sound() {
    for (const person of now?.room?.remoteParticipants.values() ?? []) {
      const all = (now.chosen.loud ?? 100) / 100;
      person.setVolume((volumes[person.identity] ?? 1) * all);
      person.setVolume((screens[person.identity] ?? 1) * all, lk.Track.Source.ScreenShareAudio);
      for (const shown of person.audioTrackPublications.values()) for (const element of shown.track?.attachedElements ?? []) element.muted = deaf;
    }
  }

  /** What apps in a call say to each other: what is played together. The words are Rust's. */
  const TOPIC = 'purrlor.together';
  const say = ({ to, text }) => now?.room?.localParticipant.publishData(new TextEncoder().encode(text), { reliable: true, topic: TOPIC, destinationIdentities: to ? [to] : undefined }).catch((error) => console.info('not said:', error?.message));

  // --- A shared screen in a window of its own -----------------------------------------------------------------
  /** `{ who, window, video, track, info }`. One at a time. */
  let apart = null;
  function unlook() {
    if (!apart?.track) return;
    apart.track.stopObservingElementInfo(apart.info);
    apart.track = null;
    apart.video.srcObject = null;
  }
  function inWindow(who) {
    const same = apart?.who === who && !apart.window.closed;
    closeWindow();
    if (same) return;
    const window = open('', 'purrlor-screen', 'width=960,height=540');
    if (!window) return tell({ call: now?.id, no: 'window', why: 'failed' });
    window.document.title = 'Shared screen · Purrlor';
    Object.assign(window.document.body.style, { margin: 0, background: '#000', overflow: 'hidden' });
    const video = window.document.createElement('video');
    Object.assign(video, { autoplay: true, muted: true });
    Object.assign(video.style, { width: '100vw', height: '100vh', objectFit: 'contain' });
    window.document.body.replaceChildren(video);
    // LiveKit sends a picture as large as it is shown, and none that isn't seen. It can't look into another window.
    const info = { element: video, width: () => window.innerWidth * devicePixelRatio, height: () => window.innerHeight * devicePixelRatio, visible: true, pictureInPicture: true, visibilityChangedAt: undefined, observe() {}, stopObserving() {} };
    window.addEventListener('resize', () => info.handleResize?.());
    window.addEventListener('pagehide', () => apart?.window === window && (unlook(), (apart = null)));
    apart = { who, window, video, track: null, info };
    hang();
  }
  function closeWindow() {
    const before = apart;
    unlook();
    apart = null;
    before?.window.close();
  }

  // --- The call --------------------------------------------------------------------------------------------
  const hearing = ({ echo = true, noise = true, gain = true, input }) => ({ echoCancellation: echo, noiseSuppression: noise, autoGainControl: gain, ...device(input) });
  const device = (id) => (id ? { deviceId: { ideal: id } } : {});
  /** The codec computers can make on their graphics card, for screens. */
  const h264 = () => RTCRtpSender.getCapabilities?.('video')?.codecs.some((codec) => codec.mimeType === 'video/H264');

  // --- A locked phone --------------------------------------------------------------------------------------
  // Android puts the whole browser to sleep soon after the phone is locked or another app is opened, and the call
  // ends for everyone else, unless the browser uses the microphone or plays something. Whoever joined muted does
  // neither: what others say doesn't count as playing. So silence is played for as long as there is a call, and the
  // phone shows it as what is playing. The Android app has a service of its own for this.
  const phone = /Android|iPhone|iPad/.test(navigator.userAgent) && !location.hostname.startsWith('dioxus.');
  let silence = null;
  let resting = 0;
  function stayAwake() {
    clearTimeout(resting);
    if (!phone) return;
    if (!silence) {
      // Under five seconds it would count as a mere noise, which keeps nothing awake.
      const [rate, seconds] = [8000, 20];
      const wave = new DataView(new ArrayBuffer(44 + rate * seconds));
      new Uint8Array(wave.buffer).fill(128, 44);
      [...'RIFF'].forEach((letter, at) => wave.setUint8(at, letter.charCodeAt()));
      [...'WAVEfmt '].forEach((letter, at) => wave.setUint8(8 + at, letter.charCodeAt()));
      [...'data'].forEach((letter, at) => wave.setUint8(36 + at, letter.charCodeAt()));
      for (const [at, value] of [[4, 36 + rate * seconds], [16, 16], [24, rate], [28, rate], [40, rate * seconds]]) wave.setUint32(at, value, true);
      for (const [at, value] of [[20, 1], [22, 1], [32, 1], [34, 8]]) wave.setUint16(at, value, true);
      silence = new Audio(URL.createObjectURL(new Blob([wave], { type: 'audio/wav' })));
      silence.loop = true;
      // Another app's sound may have stopped it.
      document.addEventListener('visibilitychange', () => now && document.visibilityState === 'visible' && stayAwake());
    }
    // Pausing it there would only put the call to sleep.
    const about = { title: 'In a call', artist: 'Purrlor', artwork: [{ src: '/icon-192.png', sizes: '192x192', type: 'image/png' }] };
    window.purrlor.onKeys('call', { about, keys: { play() {}, pause() {} } });
    silence.play().catch((error) => console.info('the call may end when the phone is locked:', error?.name));
  }
  function rest() {
    clearTimeout(resting);
    if (!silence) return;
    silence.pause();
    window.purrlor.onKeys('call', null);
  }
  /** The call broke off or is over. One that broke off is joined again for a while (`TRIES` in call.rs), awake. */
  function over(id, why) {
    if (why === 'lost') resting = setTimeout(rest, 180_000);
    else rest();
    tell({ call: id, over: why });
  }

  /** Why a call ended that nobody here ended. */
  const ended = (reason) => ({
    [lk.DisconnectReason.DUPLICATE_IDENTITY]: 'elsewhere', [lk.DisconnectReason.PARTICIPANT_REMOVED]: 'removed', [lk.DisconnectReason.ROOM_DELETED]: 'gone',
  })[reason] ?? 'lost';

  async function join({ call: id, channel, address, token, deaf: quiet, volumes: loud, screens: shared, chosen }) {
    const before = now?.room;
    const call = (now = { id, channel, address, room: null, chosen });
    [deaf, volumes, screens, said] = [quiet, loud, shared, ''];
    stayAwake();
    try {
      await before?.disconnect();
      await kit();
      if (now !== call) return;
      const room = (call.room = new lk.Room({
        adaptiveStream: true,
        dynacast: true,
        audioCaptureDefaults: hearing(chosen),
        videoCaptureDefaults: { ...device(chosen.camera), resolution: lk.VideoPresets.h720.resolution },
        audioOutput: chosen.output ? { deviceId: chosen.output } : undefined,
      }));
      const { RoomEvent } = lk;
      const heard = [
        'ParticipantConnected', 'ParticipantDisconnected', 'TrackMuted', 'TrackUnmuted', 'TrackPublished', 'TrackUnpublished', 'LocalTrackPublished', 'LocalTrackUnpublished',
        'TrackSubscribed', 'TrackUnsubscribed', 'ActiveSpeakersChanged', 'ConnectionQualityChanged', 'ConnectionStateChanged', 'AudioPlaybackStatusChanged',
      ];
      for (const what of heard) room.on(RoomEvent[what], () => {
        if (now !== call) return;
        hang();
        changed();
      });
      room.on(RoomEvent.TrackSubscribed, (track) => {
        if (track.kind === 'audio') track.attach();
        if (now === call) sound();
      });
      room.on(RoomEvent.TrackUnsubscribed, (track) => track.kind === 'audio' && track.detach());
      room.on(RoomEvent.DataReceived, (data, person, _, topic) => {
        if (now === call && person && topic === TOPIC && data.length <= 8000) tell({ call: id, who: person.identity, said: new TextDecoder().decode(data) });
      });
      room.on(RoomEvent.Disconnected, (reason) => {
        if (now !== call) return;
        now = null;
        hang();
        over(id, ended(reason));
      });
      await room.connect(address, token);
      if (now !== call) return room.disconnect();
      hang();
      report();
    } catch (error) {
      if (now !== call) return;
      console.info('no call:', error?.message);
      now = null;
      call.room?.disconnect();
      over(id, 'lost');
    }
  }

  // This page came with the addresses it may connect to. If calls are somewhere else since, only a new page helps.
  addEventListener('securitypolicyviolation', ({ effectiveDirective, blockedURI }) => {
    if (!now?.address || effectiveDirective !== 'connect-src' || URL.parse(blockedURI)?.host !== new URL(now.address).host) return;
    const { id } = now;
    leave();
    tell({ call: id, over: 'old' });
  });

  function leave() {
    const room = now?.room;
    now = null;
    rest();
    hang();
    room?.disconnect();
  }

  // A page that goes away has no time to end the call itself, and LiveKit would wait for it to come back.
  addEventListener('pagehide', () => {
    if (now) fetch('/api/v1/voice/leave', { method: 'POST', keepalive: true, headers: { 'content-type': 'application/json' }, body: JSON.stringify({ channel: now.channel }) }).catch(() => {});
  });

  // One change of the microphone at a time, and always the last one asked for.
  let [wanted, busy] = [false, false];
  async function microphone(on) {
    wanted = on;
    if (busy) return;
    busy = true;
    try {
      for (let done; done !== wanted; ) {
        done = wanted;
        const call = now;
        const me = call?.room?.localParticipant;
        if (!me) break;
        const shown = me.getTrackPublication(lk.Track.Source.Microphone);
        if (shown) await (done ? shown.unmute() : shown.mute());
        else {
          // Silent from the start, so that nothing is heard before it should be.
          const track = await lk.createLocalAudioTrack(hearing(call.chosen));
          await track.mute();
          if (now !== call) {
            track.stop();
            break;
          }
          await me.publishTrack(track, { source: lk.Track.Source.Microphone });
          done = false;
        }
      }
    } catch (error) {
      no('mic', error);
    } finally {
      busy = false;
      changed();
    }
  }

  async function camera({ on }) {
    const call = now;
    try {
      await call?.room?.localParticipant.setCameraEnabled(on, { ...device(call.chosen.camera), resolution: lk.VideoPresets.h720.resolution });
    } catch (error) {
      no('camera', error);
    }
    if (now === call) {
      hang();
      changed();
    }
  }

  /** `all` also sends the computer's sound. Otherwise there is only a tab's own, or a window's where the browser
   *  can take that alone: what else plays here is nobody's business. The call itself is never sent back. */
  async function screen({ on, all }) {
    const call = now;
    const me = call?.room?.localParticipant;
    if (!me) return;
    try {
      const { Source } = lk.Track;
      const stop = async () => {
        for (const source of [Source.ScreenShare, Source.ScreenShareAudio]) {
          const shown = me.getTrackPublication(source);
          if (shown?.track) await me.unpublishTrack(shown.track, true);
        }
        changed();
      };
      await stop();
      if (!on) return;
      const stream = await navigator.mediaDevices.getDisplayMedia({
        video: { width: { ideal: 1920 }, height: { ideal: 1080 }, frameRate: { ideal: 60 } },
        audio: { echoCancellation: false, noiseSuppression: false, autoGainControl: false, restrictOwnAudio: true },
        systemAudio: all ? 'include' : 'exclude',
        ...(all ? {} : { windowAudio: 'window' }),
      });
      const [picture] = stream.getVideoTracks();
      const [hearing] = stream.getAudioTracks();
      if (now !== call) return stream.getTracks().forEach((track) => track.stop());
      // The browser's own button to stop.
      picture.addEventListener('ended', stop);
      // Movement before sharpness: a game or a video is a slideshow otherwise.
      picture.contentHint = 'motion';
      await me.publishTrack(picture, { source: Source.ScreenShare, videoCodec: h264() ? 'h264' : 'vp8', screenShareEncoding: { maxBitrate: 8_000_000, maxFramerate: 60, priority: 'high' } });
      if (hearing) await me.publishTrack(hearing, { source: Source.ScreenShareAudio, audioPreset: lk.AudioPresets.musicHighQualityStereo, dtx: false, red: false });
      if (picture.readyState === 'ended') await stop();
    } catch (error) {
      // Closing the browser's window without choosing is an answer, and looks the same as not being allowed.
      if (error?.name !== 'NotAllowedError') no('screen', error);
    }
    if (now === call) {
      hang();
      changed();
    }
  }

  // --- Who comes and goes ------------------------------------------------------------------------------------
  /** Each note: from one pitch to another, when it starts, how long, and how loud. */
  const CUES = {
    join: [[440, 660, 0, 0.15, 0.25]], leave: [[520, 340, 0, 0.18, 0.22]],
    on: [[523, 523, 0, 0.12, 0.3], [659, 659, 0.1, 0.15, 0.3]], off: [[523, 330, 0, 0.2, 0.26]],
    test: [[523, 523, 0, 0.3, 0.25], [784, 784, 0.18, 0.3, 0.25]],
  };
  async function cue({ what, output }) {
    const context = new AudioContext();
    try {
      if (output) await context.setSinkId?.(output).catch(() => {});
      // A browser plays nothing until someone has touched the page. Later it would be wrong.
      context.resume().catch(() => {});
      for (let times = 0; context.state !== 'running'; times++) {
        if (times === 10) return;
        await new Promise((done) => setTimeout(done, 30));
      }
      for (const [from, to, at, long, loud] of CUES[what] ?? []) {
        const start = context.currentTime + at;
        const source = context.createOscillator();
        const gain = context.createGain();
        source.frequency.setValueAtTime(from, start);
        source.frequency.exponentialRampToValueAtTime(to, start + long);
        // It fades in for a moment, or it would begin with a click.
        gain.gain.setValueAtTime(0.0001, start);
        gain.gain.exponentialRampToValueAtTime(loud, start + 0.008);
        gain.gain.exponentialRampToValueAtTime(0.001, start + long);
        source.connect(gain).connect(context.destination);
        source.start(start);
        source.stop(start + long);
      }
      await new Promise((done) => setTimeout(done, 1000));
    } finally {
      context.close();
    }
  }

  // --- Devices ---------------------------------------------------------------------------------------------
  /** What there is to choose from, now and when something is plugged in. Without leave the names are empty. */
  function devices(_, tell) {
    const media = navigator.mediaDevices;
    const list = async () => {
      const all = (await media?.enumerateDevices().catch(() => [])) ?? [];
      const of = (kind) => all.filter((one) => one.kind === kind && one.deviceId && one.label && one.deviceId !== 'default').map((one) => ({ id: one.deviceId, name: one.label }));
      tell({
        inputs: of('audioinput'), outputs: of('audiooutput'), cameras: of('videoinput'),
        // A browser that can't choose the speaker doesn't list any.
        hidden: all.some((one) => one.kind === 'audioinput' && !one.label), can: !!media,
      });
    };
    media?.addEventListener('devicechange', list);
    listing = list;
    list();
    return () => {
      media?.removeEventListener('devicechange', list);
      listing = null;
    };
  }
  let listing = null;
  /** Asks for the microphone, only to see the names. */
  async function names() {
    try {
      (await navigator.mediaDevices.getUserMedia({ audio: true })).getTracks().forEach((track) => track.stop());
    } catch (error) {
      no('mic', error);
    }
    listing?.();
  }

  async function choose(chosen) {
    if (!now) return;
    const before = now.chosen;
    now.chosen = chosen;
    const { room } = now;
    if (!room) return;
    sound();
    // A microphone listens otherwise only once it is opened anew.
    if (['echo', 'noise', 'gain'].some((part) => before[part] !== chosen[part])) {
      room.options.audioCaptureDefaults = hearing(chosen);
      const mic = room.localParticipant.getTrackPublication(lk.Track.Source.Microphone)?.track;
      await mic?.restartTrack(hearing(chosen)).catch((error) => no('mic', error));
    }
    for (const [part, kind, what] of [['input', 'audioinput', 'mic'], ['output', 'audiooutput', 'speaker'], ['camera', 'videoinput', 'camera']]) {
      if (before[part] !== chosen[part]) await room.switchActiveDevice(kind, chosen[part] || 'default', false).catch((error) => no(what, error));
    }
  }

  /** How loud the microphone is, ten times a second, and, with `hear`, its sound as others get it. */
  function test(about, tell) {
    const { chosen, hear } = JSON.parse(about);
    let [over, end] = [false, () => {}];
    (async () => {
      const stream = await navigator.mediaDevices.getUserMedia({ audio: hearing(chosen) });
      const context = new AudioContext();
      const meter = context.createAnalyser();
      context.createMediaStreamSource(stream).connect(meter);
      const wave = new Float32Array(meter.fftSize);
      const often = setInterval(() => {
        meter.getFloatTimeDomainData(wave);
        // As an ear hears it: half as many decibels are half as loud. Silence is at -60.
        const power = Math.sqrt(wave.reduce((sum, one) => sum + one * one, 0) / wave.length);
        tell({ level: Math.max(0, 1 + Math.log10(Math.max(power, 1e-6)) / 3) });
      }, 100);
      const sound = hear && document.createElement('audio');
      end = () => {
        clearInterval(often);
        if (sound) sound.srcObject = null;
        stream.getTracks().forEach((track) => track.stop());
        context.close();
      };
      if (over) return end();
      if (!sound) return;
      if (chosen.output) await sound.setSinkId?.(chosen.output).catch(() => {});
      sound.srcObject = stream;
      await sound.play();
    })().catch((error) => over || tell({ no: cause(error) }));
    return () => {
      over = true;
      end();
    };
  }

  return {
    test, say, cue, apart: inWindow,
    tile, devices, names, join, leave, microphone, camera, screen, choose,
    deafen(on) {
      deaf = on;
      sound();
    },
    volume({ who, loud, screen }) {
      (screen ? screens : volumes)[who] = loud;
      sound();
    },
    /** A browser plays nothing until someone has touched the page. */
    listen: () => now?.room?.startAudio(),
  };
};
