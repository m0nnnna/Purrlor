import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { checkCode, describeState } from '../src/options';

const TOKEN = 'b'.repeat(64);

describe('options page', () => {
  it('says not paired, and nothing about a connection', () => {
    expect(describeState({ pairing: null, rejected: false, connected: false })).toEqual({
      state: 'Not paired',
      connection: '',
      notice: '',
    });
  });

  it('shows the port and a masked code, never the token', () => {
    const v = describeState({ pairing: { port: 47819, token: TOKEN }, rejected: false, connected: true });
    expect(v.state).toBe('Paired with Purrlor on port 47819 (purrlor-pair:47819:••••)');
    expect(v.connection).toBe('Connected');
    expect(JSON.stringify(v)).not.toContain(TOKEN);
    const off = describeState({ pairing: { port: 47819, token: TOKEN }, rejected: false, connected: false });
    expect(off.connection).toMatch(/^Not connected/);
  });

  it('asks for a new code after Purrlor refused the old one', () => {
    const notice = describeState({ pairing: null, rejected: true, connected: false }).notice;
    expect(notice).toMatch(/reset the pairing code in Purrlor/i);
    expect(notice).toMatch(/Settings/);
    expect(notice).toMatch(/paste the new code/i);
  });

  it('accepts only a valid pairing code', () => {
    expect(checkCode(` purrlor-pair:47819:${TOKEN} `)).toEqual({ ok: true, pairing: { port: 47819, token: TOKEN } });
    for (const bad of ['', 'hello', `purrlor-pair:80:${TOKEN}`, 'purrlor-pair:47819:xyz']) {
      const r = checkCode(bad);
      expect(r.ok).toBe(false);
      if (!r.ok) expect(r.error).toMatch(/pairing code/i);
    }
  });

  it('loads its script from a file (no inline script) and never uses innerHTML', () => {
    const html = readFileSync(new URL('../src/options.html', import.meta.url), 'utf8');
    expect(html).toContain('<script src="options.js"></script>');
    expect(html.match(/<script/g)).toHaveLength(1);
    const ts = readFileSync(new URL('../src/options.ts', import.meta.url), 'utf8');
    expect(ts).not.toMatch(/innerHTML|outerHTML|insertAdjacentHTML/);
  });
});
