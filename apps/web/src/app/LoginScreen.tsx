import { useRef, useState, type FormEvent } from 'react';
import { Wallpaper } from '../components/Wallpaper';
import { ACCOUNT_DELETED_FLAG } from './YourDataSettings';
import { loginWithPassword } from '../matrix/login';
import { enterDemoMode } from '../demo/demoMode';
import { getRuntimeConfig, homeserverDisplayName } from './runtimeConfig';
import { TermsNotice } from './TermsOfService';
import { LoginFeedPreview } from '../features/publicWeb/LoginFeedPreview';
import { BASE } from './oldVersion';
import './LoginScreen.css';

type LoginScreenProps = {
  onLoggedIn: () => void;
  onSwitchToRegister: () => void;
};

export function LoginScreen({ onLoggedIn, onSwitchToRegister }: LoginScreenProps) {
  const lockedHomeserver = getRuntimeConfig().homeserver;
  const [server, setServer] = useState(lockedHomeserver ?? 'matrix.org');
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const [error, setError] = useState<string>();
  const [submitting, setSubmitting] = useState(false);
  const usernameRef = useRef<HTMLInputElement>(null);
  // Just deleted an account (YourDataSettings): say so once, then forget it.
  const [accountDeleted] = useState(() => {
    try {
      const deleted = sessionStorage.getItem(ACCOUNT_DELETED_FLAG) === '1';
      sessionStorage.removeItem(ACCOUNT_DELETED_FLAG);
      return deleted;
    } catch {
      return false;
    }
  });

  const handleSubmit = async (evt: FormEvent) => {
    evt.preventDefault();
    setError(undefined);
    setSubmitting(true);
    try {
      await loginWithPassword(server, username, password);
      onLoggedIn();
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Login failed');
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div className="nu-login" data-nu-role="login-screen">
      <Wallpaper />
      <form className="nu-login__form" onSubmit={handleSubmit}>
        <img className="nu-login__mascot" src={`${BASE}icon-192.png`} alt="" />
        <h1 className="nu-login__title">Purrlor</h1>
        {accountDeleted && (
          <p className="nu-login__notice" role="status" data-nu-role="login-account-deleted">
            Your account has been deleted. Thanks for being here.
          </p>
        )}
        {lockedHomeserver ? (
          <p className="nu-login__server" data-nu-role="login-locked-homeserver">
            Signing in to <strong>{homeserverDisplayName(lockedHomeserver)}</strong>
          </p>
        ) : (
          <label className="nu-login__field">
            Homeserver
            <input
              className="nu-login__input"
              value={server}
              onChange={(e) => setServer(e.target.value)}
              placeholder="matrix.org or https://your-server"
            />
          </label>
        )}
        <label className="nu-login__field">
          Username
          <input
            ref={usernameRef}
            className="nu-login__input"
            value={username}
            onChange={(e) => setUsername(e.target.value)}
            autoComplete="username"
          />
        </label>
        <label className="nu-login__field">
          Password
          <input
            className="nu-login__input"
            type="password"
            value={password}
            onChange={(e) => setPassword(e.target.value)}
            autoComplete="current-password"
          />
        </label>
        {error && (
          <p className="nu-login__error" data-nu-role="login-error">
            {error}
          </p>
        )}
        <button className="nu-login__submit" type="submit" disabled={submitting}>
          {submitting ? 'Logging in…' : 'Log in'}
        </button>
        <button type="button" className="nu-login__switch" onClick={onSwitchToRegister} disabled={submitting}>
          Need an account? Register
        </button>
        <button
          type="button"
          className="nu-login__switch"
          data-nu-role="login-demo"
          onClick={enterDemoMode}
          disabled={submitting}
        >
          Just looking? Take a tour with sample data
        </button>
        <TermsNotice lead="By making an account you agree to our" />
      </form>
      <LoginFeedPreview
        onSignIn={() => {
          usernameRef.current?.scrollIntoView({ behavior: 'smooth', block: 'center' });
          usernameRef.current?.focus({ preventScroll: true });
        }}
      />
    </div>
  );
}
