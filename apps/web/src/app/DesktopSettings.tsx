import { useEffect, useRef, useState } from 'react';
import {
  desktopBridge,
  type DesktopBridge,
  type DesktopInfo,
  type DesktopSettings as Settings,
  type DesktopUpdate,
  type XPairing,
  type XSource,
} from '../desktop/desktopBridge';
import { clearXCache, readXPairing } from '../desktop/xTimeline';
import './VoiceSettings.css';

/**
 * Account Settings → Desktop, shown only inside the desktop app: its own settings, which it keeps
 * in its settings file on this PC (apps/desktop), not in the browser storage or on the server.
 */
export function DesktopSettings() {
  const bridge = desktopBridge();
  const [info, setInfo] = useState<DesktopInfo>();
  const [error, setError] = useState<string>();

  useEffect(() => {
    if (!bridge) return;
    bridge
      .request<DesktopInfo>('getInfo')
      .then(setInfo)
      // Desktop 1.0.0 has no bridge: it never answers.
      .catch(() => setError('Update the Purrlor desktop app to change its settings here.'));
    // The tray menu can change them too.
    const offSettings = bridge.on('settings', (data) =>
      setInfo((current) => (current ? { ...current, settings: data as Settings } : current))
    );
    const offUpdate = bridge.on('update', (data) =>
      setInfo((current) => (current ? { ...current, update: data as DesktopUpdate } : current))
    );
    return () => {
      offSettings();
      offUpdate();
    };
  }, [bridge]);

  if (!bridge) return null;

  const set = async <K extends keyof Settings>(name: K, value: Settings[K]): Promise<boolean> => {
    if (!info) return false;
    const before = info;
    setInfo({ ...info, settings: { ...info.settings, [name]: value } });
    try {
      await bridge.request('setSetting', { name, value });
      return true;
    } catch (err) {
      setInfo(before);
      setError(err instanceof Error ? err.message : 'Couldn’t change that');
      return false;
    }
  };

  return (
    <div className="nu-desktop-settings" data-nu-role="desktop-settings">
      {info && (
        <>
          <label className="nu-field__checkbox-row">
            <input
              type="checkbox"
              data-nu-role="desktop-start-with-windows"
              checked={info.settings.startWithWindows}
              onChange={(e) => void set('startWithWindows', e.target.checked)}
            />
            {info.platform === 'linux' ? 'Start Purrlor when you log in (in the tray)' : 'Start Purrlor with Windows (in the tray)'}
          </label>
          <div className="nu-field">
            <label className="nu-field__checkbox-row">
              <input
                type="checkbox"
                data-nu-role="desktop-close-to-tray"
                checked={info.settings.closeToTray}
                onChange={(e) => void set('closeToTray', e.target.checked)}
              />
              Closing the window keeps Purrlor running in the tray
            </label>
            <span className="nu-field__hint">
              So you keep getting notifications and stay in voice. Off, the close button quits Purrlor.
            </span>
          </div>
          <div className="nu-field">
            <label className="nu-field__checkbox-row">
              <input
                type="checkbox"
                data-nu-role="desktop-x-timeline"
                checked={info.settings.xTimeline ?? false}
                onChange={(e) => {
                  const on = e.target.checked;
                  void set('xTimeline', on).then((ok) => {
                    if (ok && !on) clearXCache();
                  });
                }}
              />
              Show my X timeline in the Feed
            </label>
            <span className="nu-field__hint" data-nu-role="desktop-x-timeline-hint">
              Your own X timeline, read on this PC with your own X login. Nothing goes to Purrlor’s servers.
            </span>
            {info.settings.xTimeline === true && <XSourceSettings bridge={bridge} />}
          </div>
          <div className="nu-field">
            <div>
              <button type="button" className="nu-button nu-button--secondary" onClick={() => void bridge.request('changeServer')}>
                Change server…
              </button>
            </div>
          </div>
          {info.update && (
            <UpdateSection
              version={info.version}
              update={info.update}
              autoUpdate={info.settings.autoUpdate ?? true}
              onAutoUpdate={(on) => void set('autoUpdate', on)}
              onCheck={() => void bridge.request('checkForUpdates').catch(() => undefined)}
              onInstall={() => void bridge.request('installUpdate').catch(() => undefined)}
            />
          )}
          {!info.update && <p className="nu-field__hint">Purrlor desktop {info.version}</p>}
        </>
      )}
      {error && <p className="nu-field__error">{error}</p>}
    </div>
  );
}

const POLL_MS = 3000;

/**
 * Under the X timeline checkbox: where the timeline comes from, and for the Chrome extension its
 * pairing. The code is a credential for the local feed channel: it lives only in this component's
 * state (gone when the setting goes off or the source changes), is shown only in the read-only field
 * and goes nowhere but the clipboard when you press Copy.
 */
function XSourceSettings({ bridge }: { bridge: DesktopBridge }) {
  const [pairing, setPairing] = useState<XPairing | null>(null);
  const [confirmReset, setConfirmReset] = useState(false);
  const [copy, setCopy] = useState<'idle' | 'copied' | 'failed'>('idle');
  const [problem, setProblem] = useState<string>();
  const source = pairing?.source ?? null;
  const code = pairing?.code ?? null;
  // Only the newest request's reply counts: a poll in flight before a Reset or a choice is dropped.
  const seq = useRef(0);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  useEffect(() => setCopy('idle'), [code]);

  const ask = async (method: string, params?: unknown): Promise<void> => {
    const n = ++seq.current;
    const raw = await (params === undefined ? bridge.request<unknown>(method) : bridge.request<unknown>(method, params));
    if (!mounted.current || n !== seq.current) return;
    const next = readXPairing(raw);
    if (!next) return;
    // A reply that isn't for the extension never carries a code into state.
    setPairing(next.source === 'extension' ? next : { ...next, code: null });
    setProblem(undefined);
  };

  useEffect(() => {
    ask('xGetPairing').catch(() => undefined);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [bridge]);

  useEffect(() => {
    if (source !== 'extension') return;
    const id = setInterval(() => ask('xGetPairing').catch(() => undefined), POLL_MS);
    return () => clearInterval(id);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [bridge, source]);

  const choose = async (next: XSource) => {
    setProblem(undefined);
    setConfirmReset(false);
    // The code goes at once; the source changes only when the app says so.
    if (next === 'window') setPairing((p) => (p ? { ...p, code: null } : p));
    try {
      await ask('xSetSource', { source: next });
    } catch (err) {
      setProblem(err instanceof Error ? err.message : 'Couldn’t change that');
    }
  };

  const reset = async () => {
    if (!confirmReset) {
      setConfirmReset(true);
      return;
    }
    setConfirmReset(false);
    setCopy('idle');
    try {
      await ask('xResetPairing');
    } catch (err) {
      setProblem(err instanceof Error ? err.message : 'Couldn’t reset the pairing');
    }
  };

  const copyCode = () => {
    if (!code) return;
    const write = navigator.clipboard?.writeText?.(code);
    if (!write) return setCopy('failed');
    write.then(() => setCopy('copied')).catch(() => setCopy('failed'));
  };

  if (!pairing) return null;
  return (
    <div className="nu-field" data-nu-role="desktop-x-source">
      <label className="nu-field__checkbox-row">
        <input
          type="radio"
          name="desktop-x-source"
          data-nu-role="desktop-x-source-extension"
          checked={pairing.source === 'extension'}
          onChange={() => void choose('extension')}
        />
        Chrome extension (use your normal browser, works with passkeys)
      </label>
      <label className="nu-field__checkbox-row">
        <input
          type="radio"
          name="desktop-x-source"
          data-nu-role="desktop-x-source-window"
          checked={pairing.source === 'window'}
          onChange={() => void choose('window')}
        />
        Built-in window (username and password only)
      </label>
      <span className="nu-field__hint" data-nu-role="desktop-x-source-hint">
        {pairing.source === 'extension'
          ? 'Purrlor reads your X timeline through the Chrome extension in your browser. Nothing is stored on Purrlor’s servers.'
          : 'Purrlor opens x.com in a hidden window on this PC with your own X login and shows the posts here. Nothing goes to Purrlor’s servers. Turning it off signs this out of X in Purrlor.'}
      </span>
      {pairing.source === 'extension' && (
        <>
          {pairing.portBusy ? (
            <p className="nu-field__error">
              Purrlor couldn’t open its local port; close the program using ports 47819 to 47837 and try again.
            </p>
          ) : (
            pairing.code && (
              <div>
                <input
                  type="text"
                  readOnly
                  className="nu-input"
                  aria-label="Pairing code"
                  data-nu-role="desktop-x-pairing-code"
                  value={pairing.code}
                  onFocus={(e) => e.currentTarget.select()}
                />{' '}
                <button type="button" className="nu-button nu-button--secondary" onClick={copyCode}>
                  {copy === 'copied' ? 'Copied' : 'Copy'}
                </button>
                {copy === 'failed' && <p className="nu-field__error">Couldn’t copy; select the code and copy it by hand</p>}
              </div>
            )
          )}
          <span className="nu-field__hint" data-nu-role="desktop-x-connected">
            {pairing.connected ? 'Connected' : 'Not connected'}
          </span>
          <ol className="nu-field__hint">
            <li>Install the extension from apps/extension/dist: open chrome://extensions, turn on Developer mode and press “Load unpacked”.</li>
            <li>Open the extension’s options page.</li>
            <li>Paste the pairing code above.</li>
            <li>Open the Feed’s X tab.</li>
          </ol>
          <div>
            <button
              type="button"
              className="nu-button nu-button--secondary"
              data-nu-role="desktop-x-reset-pairing"
              onClick={() => void reset()}
            >
              {confirmReset ? 'Click again to reset pairing' : 'Reset pairing'}
            </button>
          </div>
        </>
      )}
      {problem && <p className="nu-field__error">{problem}</p>}
    </div>
  );
}

function updateText(version: string, update: DesktopUpdate): string {
  switch (update.state) {
    case 'checking':
      return 'Checking for updates…';
    case 'downloading':
      return `Downloading ${update.version}…`;
    case 'ready':
      return `${update.version} is ready. Restart Purrlor to update, or it updates next time you quit it.`;
    case 'upToDate':
      return `Purrlor desktop ${version}, up to date.`;
    case 'failed':
      return update.version ? `${update.version} is out. ${update.error ?? ''}` : (update.error ?? 'Couldn’t check for updates.');
    default:
      return `Purrlor desktop ${version}`;
  }
}

/** Desktop 1.2.0 on: the app's version, its auto-update, and the restart that installs one. */
function UpdateSection(props: {
  version: string;
  update: DesktopUpdate;
  autoUpdate: boolean;
  onAutoUpdate: (on: boolean) => void;
  onCheck: () => void;
  onInstall: () => void;
}) {
  const { version, update } = props;
  const busy = update.state === 'checking' || update.state === 'downloading';
  return (
    <div className="nu-field" data-nu-role="desktop-update">
      Updates
      {update.automatic && (
        <label className="nu-field__checkbox-row">
          <input
            type="checkbox"
            data-nu-role="desktop-auto-update"
            checked={props.autoUpdate}
            onChange={(e) => props.onAutoUpdate(e.target.checked)}
          />
          Download updates automatically
        </label>
      )}
      <span className="nu-field__hint" data-nu-role="desktop-update-status">
        {updateText(version, update)}{' '}
        {update.state === 'failed' && update.releaseUrl && <a href={update.releaseUrl}>Release page</a>}
      </span>
      <div>
        {update.state === 'ready' ? (
          <button type="button" className="nu-button nu-button--primary" onClick={props.onInstall}>
            Restart to update
          </button>
        ) : (
          <button type="button" className="nu-button nu-button--secondary" disabled={busy} onClick={props.onCheck}>
            Check for updates
          </button>
        )}
      </div>
    </div>
  );
}
