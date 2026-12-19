import './XTimeline.css';

/** The "log in to X" notice and button, shared by the timeline and the notifications view. */
export function XSignedOutNotice({ message, onLogin }: { message: string; onLogin(): void }) {
  return (
    <div className="nu-x-timeline__notice" data-nu-role="x-signed-out">
      <p className="nu-feed__status">{message}</p>
      <button type="button" className="nu-button nu-button--primary" onClick={onLogin}>
        Log in
      </button>
    </div>
  );
}
