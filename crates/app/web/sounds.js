// The sounds of messages, made as they play. page.js loads this when the first one is to be heard.
// Each note: from one pitch to another, when it starts, how long, how loud, and an overtone that makes it sound struck.
(() => {
  const mallet = { ratio: 4, level: 0.3, decay: 3 };
  const glass = { ratio: 2.76, level: 0.2, decay: 2 };
  const STYLES = {
    pop: [[{ from: 380, to: 560, long: 0.07 }], [{ from: 520, to: 400, long: 0.09 }]],
    chime: [[{ from: 784, long: 0.2, loud: 0.6 }], [{ from: 659, long: 0.22, loud: 0.6 }, { from: 988, at: 0.1, long: 0.28, loud: 0.5 }]],
    drop: [[{ from: 700, to: 360, long: 0.09 }], [{ from: 1100, to: 480, long: 0.13 }]],
    tick: [[{ from: 1600, long: 0.02, loud: 0.5 }], [{ from: 1300, long: 0.025, loud: 0.5 }, { from: 1300, at: 0.07, long: 0.025, loud: 0.5 }]],
    bubble: [[{ from: 300, to: 700, long: 0.05, loud: 0.8 }], [{ from: 350, to: 800, long: 0.05, loud: 0.8 }, { from: 450, to: 1000, at: 0.07, long: 0.05, loud: 0.6 }]],
    marimba: [[{ from: 523, long: 0.25, over: mallet }], [{ from: 440, long: 0.25, over: mallet }, { from: 660, at: 0.09, long: 0.3, over: mallet }]],
    knock: [[{ from: 180, to: 140, long: 0.06, wave: 'triangle' }], [{ from: 200, to: 150, long: 0.06, wave: 'triangle' }, { from: 200, to: 150, at: 0.11, long: 0.06, wave: 'triangle' }]],
    glass: [[{ from: 1568, long: 0.3, loud: 0.35, over: glass }], [{ from: 1319, long: 0.35, loud: 0.35, over: glass }, { from: 1760, at: 0.12, long: 0.4, loud: 0.3, over: glass }]],
    hum: [[{ from: 262, long: 0.15, loud: 0.8 }], [{ from: 220, long: 0.2, loud: 0.8 }, { from: 294, at: 0.12, long: 0.22, loud: 0.7 }]],
  };
  // At full volume: well under the sounds of a call.
  const LOUDEST = 0.25;
  let context;

  function tone(from, to, wave, loud, start, end) {
    const source = context.createOscillator();
    source.type = wave;
    source.frequency.setValueAtTime(from, start);
    if (to) source.frequency.exponentialRampToValueAtTime(to, end);
    // It fades in for a moment, or it would begin with a click.
    const gain = context.createGain();
    gain.gain.setValueAtTime(0.0001, start);
    gain.gain.exponentialRampToValueAtTime(loud, start + 0.008);
    gain.gain.exponentialRampToValueAtTime(0.0001, end);
    source.connect(gain).connect(context.destination);
    source.start(start);
    source.stop(end);
  }

  globalThis.purrlorSound = (style, incoming, volume) => {
    if (!(volume > 0)) return;
    context ??= new AudioContext();
    // Asleep until someone has touched the page. What is played then would all come at once later.
    if (context.state !== 'running') {
      context.resume().catch(() => {});
      if (!navigator.userActivation?.isActive) return;
    }
    for (const note of (STYLES[style] ?? STYLES.marimba)[incoming ? 1 : 0]) {
      const start = context.currentTime + (note.at ?? 0);
      const loud = LOUDEST * volume * (note.loud ?? 1);
      tone(note.from, note.to, note.wave ?? 'sine', loud, start, start + note.long);
      if (note.over) {
        const { ratio, level, decay } = note.over;
        tone(note.from * ratio, note.to && note.to * ratio, 'sine', loud * level, start, start + Math.max(0.02, note.long / (1 + decay)));
      }
    }
  };
})();
