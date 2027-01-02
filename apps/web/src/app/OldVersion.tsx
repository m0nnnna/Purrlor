import { useEffect, useState } from 'react';
import { Modal } from '../components/Modal';
import { awaitNewVersion, MOVED_MESSAGE, NEW_HOME, onStopped } from './oldVersion';
import { MoveMyMessages } from './YourDataSettings';
import './OldVersion.css';

function Swap() {
  return (
    <a className="nu-button nu-button--primary" href={NEW_HOME} data-nu-role="old-version-swap">
      Swap to the latest version
    </a>
  );
}

/** Where a message or a post would be written. */
export function MovedNotice() {
  return (
    <div className="nu-moved" data-nu-role="old-version-notice">
      <p>{MOVED_MESSAGE}</p>
      <Swap />
    </div>
  );
}

/** For whoever has this open while the rebuilt Purrlor takes its place: nothing can be written here any more. */
export function NewVersionNotice() {
  const [here, setHere] = useState(false);
  useEffect(() => awaitNewVersion(() => setHere(true)), []);
  if (!here) return null;
  return (
    <Modal title="Purrlor has a new version" onClose={() => setHere(false)}>
      <MovedNotice />
    </Modal>
  );
}

/** A strip along the top that says which version this is, with the way over, and what a stopped click gets. */
export function OldVersionBar() {
  const [told, setTold] = useState(false);
  // The new version sends people here for their messages: `/old/?move`.
  const [moving, setMoving] = useState(() => new URLSearchParams(window.location.search).has('move'));
  useEffect(() => onStopped(() => setTold(true)), []);
  return (
    <>
      <div className="nu-old-bar" data-nu-role="old-version-bar">
        <span className="nu-old-bar__text">
          <strong>The old Purrlor.</strong> <span>You can look around, but not write.</span>
        </span>
        <button type="button" className="nu-old-bar__move" data-nu-role="old-version-move" onClick={() => setMoving(true)}>
          Move my messages
        </button>
        <a className="nu-old-bar__swap" href={NEW_HOME} data-nu-role="old-version-bar-swap">
          Latest version
        </a>
      </div>
      {told && (
        <Modal title="Purrlor has a new version" onClose={() => setTold(false)}>
          <MovedNotice />
        </Modal>
      )}
      {moving && (
        <Modal title="Move my messages" onClose={() => setMoving(false)}>
          <MoveMyMessages />
        </Modal>
      )}
    </>
  );
}
