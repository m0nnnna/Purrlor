import { describe, expect, it } from 'vitest';
import { sanitizeThemeCss } from '../themeSanitize';
import { BLIZZARD_CSS, FROSTBITE_CSS } from './ultimit';

describe.each([
  ['Frostbite', FROSTBITE_CSS],
  ['Blizzard', BLIZZARD_CSS],
])('the %s preset', (_name, css) => {
  it('survives the theme sanitizer whole', () => {
    expect(sanitizeThemeCss(css).removed).toEqual([]);
  });

  it('draws three well-formed snow tiles and loads nothing from outside', () => {
    const uris = [...css.matchAll(/url\("data:image\/svg\+xml,([^"]+)"\)/g)].map((m) => decodeURIComponent(m[1]));
    expect(uris).toHaveLength(3);
    for (const source of uris) {
      const doc = new DOMParser().parseFromString(source, 'image/svg+xml');
      expect(doc.getElementsByTagName('parsererror')).toHaveLength(0);
      expect(doc.documentElement.nodeName).toBe('svg');
    }
    expect(css).not.toMatch(/url\(['"]?https?:/);
  });

  it('only lets the snow fall when motion is welcome', () => {
    expect(css).toMatch(/@media \(prefers-reduced-motion: no-preference\)\s*\{\s*\.nu-wallpaper::after\s*\{\s*animation:/);
  });
});
