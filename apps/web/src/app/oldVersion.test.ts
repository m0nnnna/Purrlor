import { describe, expect, it } from 'vitest';
import { verdictOf } from './oldVersion';

const at = (method: string, path: string) => verdictOf(method, path.startsWith('/_matrix') ? `https://matrix.purr.example${path}` : path, 'https://purr.example');
const room = '/_matrix/client/v3/rooms/!a%3Apurr.example';

describe('the old version is read-only', () => {
  it('sends what reading, signing in and unlocking need', () => {
    for (const [method, path] of [
      ['GET', '/_matrix/client/v3/sync'],
      ['GET', `${room}/messages`],
      ['POST', '/_matrix/client/v3/login'],
      ['POST', '/_matrix/client/v3/logout'],
      ['POST', '/_matrix/client/v3/keys/upload'],
      ['POST', '/_matrix/client/v3/keys/device_signing/upload'],
      ['PUT', '/_matrix/client/v3/sendToDevice/m.room_key_request/1'],
      ['PUT', '/_matrix/client/v3/room_keys/keys?version=1'],
      ['POST', '/_matrix/client/v3/user/%40a%3Ab/filter'],
      ['PUT', '/_matrix/client/v3/user/%40a%3Ab/account_data/m.secret_storage.default_key'],
      ['POST', '/_matrix/client/v3/user/%40a%3Ab/openid/request_token'],
      ['POST', `${room}/receipt/m.read/%24x`],
      ['POST', `${room}/read_markers`],
      ['POST', '/api/public/watch/play'],
      ['POST', '/api/public/watch/catalogue'],
      ['POST', '/api/public/streams/abc/token'],
    ]) expect(at(method, path), `${method} ${path}`).toBe('send');
  });

  it('stops what would say or change something, and says so', () => {
    for (const [method, path] of [
      ['PUT', `${room}/send/m.room.message/1`],
      ['PUT', `${room}/state/xyz.nekous.video/abc`],
      ['PUT', `${room}/redact/%24x/1`],
      ['POST', `${room}/join`],
      ['POST', `${room}/leave`],
      ['POST', '/_matrix/client/v3/createRoom'],
      ['POST', '/_matrix/client/v3/join/%23room'],
      ['POST', '/_matrix/client/v3/register'],
      ['PUT', '/_matrix/client/v3/profile/%40a%3Ab/displayname'],
      ['POST', '/_matrix/client/v3/account/password'],
      ['POST', '/_matrix/client/v3/account/deactivate'],
      ['POST', '/_matrix/media/v3/upload'],
      ['POST', '/api/livekit/token'],
      ['POST', '/api/public/streams'],
      ['POST', '/api/public/streams/abc/live'],
      ['POST', '/api/public/streams/abc/moderate'],
      ['put', '/api/public/streams/abc/thumbnail'],
    ]) expect(at(method, path), `${method} ${path}`).toBe('say');
  });

  it('leaves out what nobody asked for without a word', () => {
    for (const [method, path] of [
      ['PUT', `${room}/typing/%40a%3Ab`],
      ['PUT', '/_matrix/client/v3/presence/%40a%3Ab/status'],
      ['POST', '/api/public/online'],
      ['POST', '/api/push/subscribe'],
    ]) expect(at(method, path), `${method} ${path}`).toBe('drop');
  });
});
