// What the app can look like besides its usual look. Fetched when someone opens the settings for it or puts on a look.
'use strict';
window.purrlorThemes = (() => {
  // side, bg, panel, raised, line, text, soft, faint, accent, on-accent, glow, danger, success, warning
  const NAMES = ['side', 'bg', 'panel', 'raised', 'line', 'text', 'soft', 'faint', 'accent', 'on-accent', 'glow', 'danger', 'success', 'warning'];
  const COLOURS = [
    ['2027.exe', 1, '#f3f6fb | #ffffff | #ffffff | #e3edf9 | #9cb9d7 | #111111 | #263a54 | #4c5c70 | #003399 | #ffffff | #993366 | #b51629 | #117743 | #995500'],
    ['Amber', 0, '#1c0d03 | #28150a | #221105 | #3a2010 | rgba(255, 226, 196, 0.2) | #fff4e6 | #f0d2b0 | #dcb48c | #ffb04a | #2a1404 | #ffa3bd | #ff8a8a | #8fe3b0 | #ffd98f'],
    ['Silver', 1, '#e8ebef | #ffffff | #f8f9fb | #e9ecf0 | rgba(20, 24, 30, 0.16) | #14171b | #3a414b | #545c67 | #2c5b88 | #ffffff | #a8325e | #b3322a | #1f7a49 | #8a5a00'],
    ['Verdant', 0, '#031005 | #07180a | #051408 | #0d2612 | rgba(220, 255, 205, 0.18) | #effbe9 | #cfe8c4 | #a3cc95 | #b9ff8c | #082008 | #ffe08a | #ff8a8a | #8fe3b0 | #ffd98f'],
    ['Sakura', 0, '#1a0610 | #2a0c20 | #22091a | #3b1430 | rgba(255, 210, 230, 0.2) | #fff0f6 | #f6cfe1 | #e0a9c3 | #ff8fc4 | #2a0614 | #c9b8ff | #ff8a8a | #8fe3b0 | #ffd98f'],
    ['Frostbite', 0, '#030a14 | #0a182a | #071322 | #12263d | rgba(190, 225, 255, 0.18) | #eaf4ff | #c3d8ec | #8aa5c0 | #7fe0ff | #04101c | #b9c8ff | #ff8a8a | #8fe3b0 | #ffd98f'],
    ['Blizzard', 1, '#e3edf6 | #ffffff | #f6faff | #e9f1f8 | rgba(30, 70, 110, 0.16) | #10202f | #34495e | #54687d | #1f6aa8 | #ffffff | #5b5fc7 | #b3322a | #1f7a49 | #8a5a00'],
    ['Royal Neon', 0, '#08050d | #130b1b | #0d0813 | #1b0e25 | rgba(183, 0, 255, 0.2) | #f8edff | #c9afd6 | #9a80a6 | #bc38ff | #14060f | #ff00d9 | #ff3f91 | #c5ff72 | #ffc247'],
    ['Nightfur', 0, '#0d0a13 | #1a1524 | #14101c | #241e31 | #2b2439 | #f4effa | #bdb1d0 | #9388a5 | #ffb547 | #1a1206 | #ff7ab6 | #ff5c6c | #4ade9b | #ffd166'],
    ['Y2K Chatroom', 0, '#170a22 | #2a1640 | #20112f | #3a1f52 | #5a3478 | #fdf5ff | #d8b8ee | #a78cbc | #ff52a5 | #2e2b2d | #00e0ff | #ff4d67 | #39ff8a | #ffd23f'],
    ['Lola', 0, '#0a0508 | #180e15 | #120a10 | #24141e | #3a1f2c | #fff3f8 | #e2a8c4 | #a27e8d | #ff1f8f | #201e1e | #ff8ec4 | #ff2d55 | #8fe3b0 | #ffd98f'],
    ['Foxy', 1, '#f3e3d3 | #fffaf5 | #fbf1e7 | #f5e6d8 | #e8d3c0 | #2d1b10 | #6a4a36 | #7e604d | #aa4208 | #ffffff | #c2255c | #c9273a | #267a37 | #a85600'],
    ['Halloween', 0, '#060408 | #120c16 | #0d0910 | #1c1321 | #2b1d31 | #f3eadb | #c9b59c | #917e89 | #ff7518 | #160b05 | #a56cff | #ff3b4e | #8fe33b | #ffc23d'],
  ];

  /** Behind everything: from one colour to another. */
  const ground = (from, to) => `
/* Behind the panels. */
.shell { background: linear-gradient(35deg, ${from}, ${to}); }
`;
  const snow = (colour) => {
    let seed = 11;
    const next = () => (seed = (seed * 16807) % 2147483647) / 2147483647;
    const flakes = Array.from({ length: 38 }, () => `<circle cx='${(next() * 440).toFixed()}' cy='${(next() * 440).toFixed()}' r='${(0.6 + next() ** 2 * 2.2).toFixed(1)}' opacity='${(0.35 + next() * 0.5).toFixed(2)}'/>`).join('');
    return `
/* Snow, in front of everything and in nobody's way. */
.shell::after {
  content: ""; position: fixed; inset: -440px 0 0; z-index: 3; pointer-events: none;
  background: url("data:image/svg+xml,${encodeURIComponent(`<svg xmlns='http://www.w3.org/2000/svg' width='440' height='440' fill='${colour}'>${flakes}</svg>`)}");
  animation: snowfall 26s linear infinite;
}
@keyframes snowfall { to { transform: translateY(440px); } }
`;
  };
  // No gaps between the panels, and nothing cut off.
  const SOFT = (round) => `
/* Flat columns, and round corners. */
:root { --cut: none; }
.shell > :is(.channels, .chat, .social, .empty, .members) { margin: 0 !important; border-width: 0 1px 0 0 !important; box-shadow: none !important; background-image: none; }
.avatar, .card { clip-path: none; }
.avatar, .space:not(.dms, .add) { border-radius: ${round * 1.5}px; }
.main, .wide, .box, .badge, .tools, .tile-link, .reaction, input:not([type="checkbox"]), select, textarea { border-radius: ${round}px; }
.dialog, .card { border-radius: ${round * 1.5}px; }
.channel, .member { border-radius: ${round * 0.75}px; }
`;
  const EXTRA = {
    '2027.exe': () => `
/* A personal home page, a community directory and a reply board. */
:root {
  --paper: #ffffee; --reply: #f0e0d6; --ink: #800000;
  --navy: #06399b; --bar: #6698ca; --link: #003399;
  --kitten: url("data:image/svg+xml,%3Csvg%20xmlns%3D%22http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%22%20viewBox%3D%220%200%2032%2026%22%20shape-rendering%3D%22crispEdges%22%3E%0A%3Cpath%20fill%3D%22%2311102e%22%20d%3D%22M4%201h2v1h2v2h2v1h6V4h2V2h2V1h2v7h1v2h1v6h-2v2h-2v3h4v-2h1v-5h1v-2h4v1h1v8h-2v2h-3v1h-5v1H6v-1H5v-5h1v-1H4v-2H2v-6h1V8h1z%22%2F%3E%0A%3Cpath%20fill%3D%22%23cbc1f9%22%20d%3D%22M5%202h1v1h2v2h2v1h6V5h2V3h2V2h1v6h1v2h1v6h-2v1h-2v1H7v-1H5v-1H3v-6h1V8h1zM6%2020h2v-1h10v1h1v2h6v-2h1v-6h1v-1h3v7h-2v2h-3v1h-5v1H6z%22%2F%3E%0A%3Cpath%20fill%3D%22%23fff%22%20d%3D%22M5%2010h2V8h12v2h2v5h-3v2H8v-2H5zM7%2022h4v2H7zM14%2022h4v2h-4zM27%2014h3v2h-3z%22%2F%3E%0A%3Cpath%20fill%3D%22%23ff69a0%22%20d%3D%22M6%204h1v1h1v2H6zM19%204h1v3h-2V5h1zM5%2013h3v1H5zM18%2013h3v1h-3zM12%2012h2v1h-2zM8%2018h10v2H8z%22%2F%3E%0A%3Cpath%20fill%3D%22%23211535%22%20d%3D%22M8%2010h2v3H8zM16%2010h2v3h-2zM12%2013h2v1h-2zM10%2014h2v1h-2zM14%2014h2v1h-2zM12%2021h1v3h-1z%22%2F%3E%0A%3Cpath%20fill%3D%22%23ffff30%22%20d%3D%22M12%2019h2v2h-2z%22%2F%3E%0A%3C%2Fsvg%3E");
  --wall: url("data:image/svg+xml,%3Csvg%20xmlns%3D%22http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%22%20width%3D%22114%22%20height%3D%2271%22%20shape-rendering%3D%22crispEdges%22%3E%3Cpath%20fill%3D%22%23fff%22%20d%3D%22M10%2036h1v1h-1zM55%209h2v2h-2zM84%2062h1v1h-1zM82%2020h1v1h-1zM42%2039h2v2h-2zM101%207h1v1h-1zM31%2061h1v1h-1zM1%2058h1v1H1z%22%2F%3E%3Cpath%20fill%3D%22%239ff%22%20d%3D%22M95%2036h1v7h-1zM92%2039h7v1h-7zM69%2055h2v2h-2z%22%2F%3E%3Cpath%20fill%3D%22%23f8f%22%20d%3D%22M20%207h1v9h-1zM16%2011h9v1h-9zM64%2034h2v2h-2zM46%2068h1v1h-1z%22%2F%3E%3C%2Fsvg%3E");
  --pixel-heart: url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 11 10' shape-rendering='crispEdges'%3E%3Cpath fill='%23ff3366' d='M1 0h3v1h1v1h1V1h1V0h3v1h1v4h-1v1H9v1H8v1H7v1H6v1H5V9H4V8H3V7H2V6H1V5H0V1h1Z'/%3E%3Cpath fill='%23fff' d='M1 2h1v2H1zM2 1h2v1H2z'/%3E%3C/svg%3E");
  --dim: 88%; --shade: 30%; --cut: none;
}
body { background: #e5e5e5; font: 12px/1.4 Verdana, Arial, sans-serif; }
:is(h1,h2,h3), .shell > :is(.channels,.chat,.members,.social) > header h2, .home h3 {
  font: bold 14px Arial, sans-serif; text-shadow: none; letter-spacing: 0; text-transform: none;
}
small, .quiet, .post .about { font: 11px/1.4 Verdana, sans-serif; color: #525252; }
a, .link, .places > *, .act, .who-wrote b { color: var(--link); text-decoration: underline; }
a:hover, .link:hover, .places > :hover, .act:hover:enabled { color: #c00; text-decoration: underline; }
.main:not(.danger), .wide, .chip {
  color: #000; background: #ece9d8; border: 2px outset #eee;
  min-height: 24px; padding: 2px 8px; font: 12px Arial, sans-serif;
  text-transform: none; letter-spacing: normal; box-shadow: none;
}
.wide:active, .main:active:enabled { border-style: inset; scale: none; }
input:not([type="checkbox"],[type="color"]), textarea, select, .box {
  border: 2px inset #eee; background: white; color: black; min-height: 24px; padding: 3px 5px;
}
:focus-visible { outline-color: #004b9b; }
.shell, .visitor { background: white; margin-inline: auto; max-width: 1000px; }
.shell:not(:has(> .channels, > .chat)), .visitor { max-width: 822px; }
.shell > :is(.channels,.chat,.social,.members,.empty,.thread), .shell > .channels, .rail + :is(.social,.empty) {
  background: white; border: 0; margin: 0; padding: 0; box-shadow: none;
}
.shell > :is(.channels,.chat,.social,.members) > header, .dialog .inside > header, .visitor > header {
  min-height: 32px; color: #fff; background: var(--bar); border: 0; padding: 2px 8px;
}
.shell > :is(.channels,.chat,.social,.members) > header :is(.plain,.icon,.link,small) { color: inherit; }
.rail { background: var(--navy); color: white; }
.rail .space:is(.dms,.add) { color: white; background: none; }
.rail .space:is(.dms,.add)::after { font: bold 11px Arial, sans-serif; letter-spacing: 0; text-transform: none; }
.rail .space:is(.dms,.add):hover, .rail .space.dms[aria-current] { color: #fff77e; text-decoration: underline; }
.rail .space, .avatar, .rail .space:not(.dms,.add) { border-radius: 0; clip-path: none; }
.self-menu { color: black; }
@media (min-width: 761px) {
  :root .shell { grid-template: auto auto minmax(0,1fr) auto / 0 194px minmax(0,1fr) auto; }
  .shell > .rail {
    grid-area: 2 / 1 / 3 / -1; display: grid; grid-template-columns: 1fr auto auto;
    grid-template-rows: 57px auto; border: 0; min-width: 0; padding: 0;
  }
  .rail::before {
    content: "purrlor"; padding-left: 52px; margin-left: 18px;
    background: var(--kitten) left center / 46px no-repeat;
    font: bold 32px/48px Arial, sans-serif; letter-spacing: -2px;
  }
  .rail > .clock { grid-area: 1 / 2; color: white; font: 11px Verdana, sans-serif; padding: 0; }
  .rail .self { grid-area: 1 / 3; padding: 5px 15px; }
  .rail .self-menu { inset: 55px max(8px, calc(50vw - 400px)) auto auto; }
  .rail .spaces {
    grid-area: 2 / 1 / 3 / -1; min-width: 0; flex-direction: row; gap: 0;
    overflow-x: auto; overflow-y: hidden; background: #497eae; padding: 2px 8px; scrollbar-width: thin;
  }
  .rail .spaces::before, .rail .space.dms > .icon, .rail .space.add > .icon, .rail .space::before { display: none; }
  .rail .spaces .space:is(.dms,.add) {
    width: auto; height: 16px; min-height: 0; display: flex; gap: 4px; border-right: 1px solid #c7d7eb;
    padding: 0 10px; align-items: center;
  }
  .rail .spaces .space:not(.dms,.add) { width: 22px; height: 22px; font-size: 10px; margin: 0 5px; }
  .rail .spaces .space[aria-current]:not(.dms) { outline: 2px solid #fff77e; }
  .rail .space.dms .count { position: static; order: 1; }
  .rail .space[data-unread] { outline: 1px dotted #fff77e; }
  .shell > :is(.social,.members,.channels,.chat,.empty,.thread) { grid-row: 3; }
  .shell > .channels { grid-column: 2; }
  .shell > .chat { grid-column: 3; }
  .shell > :is(.members,.thread) { grid-column: 4; }
  .shell > .ticker { grid-row: 4; }
}
.shell > .social > header { background: #fff; color: #222; border-bottom: 1px solid #ccc; }
.shell > .social > header h2 { font: bold 14px Arial, sans-serif; }
.shell > .social > header .plain { color: #003399; }
.column, .home .column { width: min(800px,100%); padding-inline: 12px; }
.places { gap: 0; min-height: 28px; background: #d5e6fa; border: 1px solid #9cbbdd; }
.places > * { min-height: 26px; padding: 2px 10px; font: bold 11px Verdana, sans-serif; }
.places > :is([aria-current],[aria-pressed="true"]) { background: white; color: black; box-shadow: none; text-decoration: none; }
.home .column::before, .visitor .column > h1:first-child:has(+ p.quiet) {
  min-height: 0; height: auto; padding: 5px 8px; margin: 10px 0 0;
  background: #fc9; color: #a33b00; font: bold 14px Arial, sans-serif; text-shadow: none;
}
.home .column::before { content: "Purrlor • Community Home"; }
.home section:not(.newcomer) > h3, .home section:not(.newcomer) > .row > h3 {
  background: var(--bar); color: white; font: bold 13px Arial, sans-serif;
  letter-spacing: 0; text-transform: none; flex: 1; padding: 3px 6px;
}
.home section h3::before { display: none !important; }
.tile-link, .to-join { background: #d5e6fa; min-height: 38px; padding: 5px; border: 1px solid white; }
/* Personal pages: contact panel on the left, custom graphic and blurbs on the right. */
.profile { display: grid; grid-template-columns: minmax(0, 36fr) minmax(0, 64fr); gap: 9px 18px; padding: 12px 0; }
.profile > .names { grid-area: 1 / 1; padding: 0; margin: 0; display: block; }
.profile .names h3 { font: bold 17px Arial, sans-serif; color: #000; }
.profile > .avatar {
  grid-area: 2 / 1; width: min(144px,100%); height: auto; aspect-ratio: 1; margin: 0;
  border: 1px solid #aaa; border-radius: 0; box-shadow: none; animation: none;
  background: hsl(var(--hue) 55% 90%); font: bold 40px Arial, sans-serif; overflow: hidden;
}
.profile > .avatar img { object-fit: cover; min-height: 0; }
.profile > .banner {
  grid-area: 1 / 2 / 3; width: 100%; margin: 0; align-self: center;
  border: 1px solid #222; background-color: black;
}
.profile > .banner:not(:has(img)) {
  background: #000;
}
.profile > .banner:not(:has(img))::before { background: var(--wall); animation: none; }
.profile > .banner:not(:has(img))::after {
  content: "Welcome to my page!";
  position: absolute; width: auto; height: auto; inset: 0; display: grid; place-items: center;
  opacity: 1; rotate: none; color: #ff80fc; text-align: center;
  padding: 0 18%; font: bold italic clamp(16px,2.3vw,25px) "Comic Sans MS", cursive;
  text-shadow: 2px 2px blue; background: var(--kitten) left 4% center / 14% auto no-repeat, var(--kitten) right 4% center / 14% auto no-repeat; box-shadow: none; animation: none;
}
.profile > .avatar::after { content: none; }
.profile > .avatar:not(:has(img)) {
  background: var(--kitten) center 40% / 70% auto no-repeat, #e7eaf9;
  align-items: end; font: bold 13px Arial, sans-serif; padding-bottom: 4px;
}
.profile > .standing { grid-column: 1; color: #287400; font: bold 11px Verdana, sans-serif; }
.profile > .numbers:empty { display: none; }
.profile > .buttons, .profile > .numbers {
  grid-column: 1; gap: 5px 10px; padding: 0 6px 6px; border: 2px solid var(--bar);
}
.profile > .buttons { grid-row: 3; }
.profile > .numbers { grid-row: 4; background: #d5e6fa; }
.profile .buttons::before, .profile .numbers::before {
  flex: 0 0 calc(100% + 12px); margin: 0 -6px; padding: 2px 5px;
  color: white; background: var(--bar); font: bold 13px Arial, sans-serif;
}
.profile .buttons::before { content: "Contact"; }
.profile .numbers::before { content: "Network"; }
.profile .buttons > :is(.main,.link,.wide), .profile .numbers .link {
  background: none; color: var(--link); text-decoration: underline; font: bold 11px Arial, sans-serif;
  min-height: 22px; padding: 0; border: none; gap: 4px;
}
.profile .buttons > :first-child::before {
  content: ""; width: 13px; height: 12px; background: var(--pixel-heart) center / contain no-repeat;
}
.profile .buttons .icon { width: 13px; height: 13px; }
.profile > .bio { grid-area: 3 / 2 / 5; padding: 0; }
.profile > .bio::before { content: "About Me:"; display: block; margin-bottom: 5px; padding: 2px 5px; color: #a43b00; background: #ffcc99; font: bold 14px Arial, sans-serif; }
.profile > .bio::after {
  content: "PURRLOR\\A 2027"; display: block; margin-top: 16px; width: 88px; padding-top: 2px; white-space: pre;
  border: 2px outset #8ecaff; padding-left: 24px; background: var(--kitten) left center / 27px auto no-repeat, #000047; color: #ffff00;
  text-align: center; font: bold 10px/12px monospace; letter-spacing: 0;
}
@media (prefers-reduced-motion: no-preference) {
  .profile > .banner:not(:has(img))::before { animation: guest-stars 18s linear infinite; }
  .profile > .bio::after { animation: web-button 3s steps(1) infinite; }
}
@keyframes guest-stars { to { background-position: 114px 71px; } }
@keyframes web-button { 50% { color: white; background-color: #762179; } }
@media (max-width: 560px) {
  .profile { grid-template-columns: 96px minmax(0,1fr); gap: 8px; }
  .profile > .avatar { grid-area: 1 / 1; }
  .profile > .names { grid-area: 1 / 2; align-self: center; }
  .profile > .banner { grid-area: 2 / 1 / 3 / -1; }
  .profile > .standing, .profile > .buttons, .profile > .bio, .profile > .numbers { grid-area: auto / 1 / auto / -1; }
}
/* WATCH, 2007. The directory has its own masthead and a row of linked tabs. */
.shell:has(.column:is(.watch,.watching)) { font: 12px/1.35 Arial, Helvetica, sans-serif; }
.shell > .social:has(.column.watch) > header {
  min-height: 63px;
  padding: 8px 14px;
  border: 0;
  gap: 8px;
}
.shell > .social:has(.column.watching) > header h2,
.shell > .social:has(.column.watch) > header h2 {
  display: flex;
  align-items: center;
  font: bold 22px/1.2 Arial, sans-serif;
  letter-spacing: -1px;
  color: white;
  flex: 0 0 auto;
  padding-right: 6px;
  background: linear-gradient(#ec4736, #aa0000);
  border-radius: 0 6px 6px 0;
  margin-right: auto;
}
.shell > .social:has(.column.watching) > header h2::before,
.shell > .social:has(.column.watch) > header h2::before {
  content: "Purrlor";
  color: #111;
  background: white;
  padding: 4px 5px 4px 0;
  margin-right: 5px;
}
.social:has(.column.watch) .find-videos { flex: 0 1 355px; gap: 4px; }
.social:has(.column.watch) .find-videos input[type="search"] {
  height: 25px; min-height: 25px; padding: 2px 5px; font: 13px Arial, sans-serif;
}
.social:has(.column.watch) .find-videos button,
.social:has(.column.watch) > header > .plain:last-child {
  width: auto; height: 25px; padding: 0 10px;
  background: linear-gradient(white,#e1e1e1); border: 1px solid #999;
  border-radius: 3px; font: bold 12px Arial, sans-serif; color: #222;
}
.social:has(.column.watch) .find-videos button::after { content: "Search"; }
.social:has(.column.watch) > header > .plain:last-child::after { content: "Upload"; }
.social:has(.column.watch) > header > .plain:last-child {
  border-color: #c99728; background: linear-gradient(#fffbc5,#ffcc4a);
}
.social:has(.column.watch) .find-videos button .icon,
.social:has(.column.watch) > header > .plain:last-child .icon { display: none; }
.social:has(.column.watch) .find-videos button:hover,
.social:has(.column.watch) > header > .plain:last-child:hover { border-color: #225aa0; color: #003bb1; }
.social:has(.column.watch) > .places {
  justify-content: start; padding: 0 12px; gap: 3px;
  background: white; border: 0; border-bottom: 4px solid #6699cc;
}
.social:has(.column.watch) > .places > * {
  background: linear-gradient(white,#e3eaf3); border: 1px solid #b2c4db; border-bottom: 0;
  padding: 3px 19px; min-height: 25px; border-radius: 5px 5px 0 0;
  text-decoration: none; font: bold 13px Arial, sans-serif;
}
.social:has(.column.watch) > .places > [aria-current] { color: white; background: #6699cc; border-color: #6699cc; }
.column.watch { padding: 10px 14px 40px; }
.grid-feed > .column.watch:has(> .grid)::before {
  content: "Browse Videos";
  display: block; background: #eee; border: 1px solid #ccc; border-bottom: 0;
  padding: 5px 9px; font: bold 15px Arial, sans-serif;
}
.column.watch > .grid {
  padding: 12px; grid-template-columns: repeat(4,minmax(0,1fr)); gap: 16px;
  border: 1px solid #ccc;
}
:is(.watch,.watching) .video-card .thumb, .watch .grid .slot:empty::before {
  aspect-ratio: 4/3; background-color: #111; border: 3px solid white; outline: 1px solid #999;
}
:is(.watch,.watching) .video-card > a:hover .thumb { outline: 2px solid #06c; }
:is(.watch,.watching) .thumb .running { inset: auto 4px 4px auto; padding: 1px 3px; font: bold 11px Arial, sans-serif; }
.watch .video-card .words, .watch .grid .slot:empty::after { height: 79px; padding: 6px 0 0; }
:is(.watch,.watching) .video-card h3 { font: bold 13px/16px Arial, sans-serif; }
:is(.watch,.watching) .video-card h3 a, .watching .more-from > h3 a { color: #0033cc; text-decoration: underline; }
:is(.watch,.watching) .video-card h3 a:hover { color: #c00; }
:is(.watch,.watching) .video-card .who-wrote { height: 17px; gap: 3px; }
:is(.watch,.watching) .video-card .who-wrote::before { content: "From:"; color: #555; }
:root .column:is(.watch,.watching) .video-card .who-wrote b { color: #0033cc; font: 11px Arial, sans-serif; }
:is(.watch,.watching) .video-card :is(.quiet,.who-wrote) { font: 11px/15px Arial, sans-serif; }

/* A video and its discussion stay in one column. More by the uploader runs alongside. */
.column.watching { width: min(800px,100%); padding-top: 10px; }
.watching > .post { padding: 0; margin: 0; background: white; border: none; min-width: 0; gap: 6px; }
.watching > .post > .video-title { order: -1; padding: 0; font: bold 19px/1.2 Arial, sans-serif; color: #222; }
.watching .watch-player { margin: 0; border: 1px solid #777; box-shadow: 0 2px 0 #ccc; }
.watching .video-title + .quiet { font: bold 12px Arial, sans-serif; text-align: right; color: #444; }
.watching > .post > header { padding: 6px; background: #f3f3f3; border: 1px solid #ccc; align-items: center; }
.watching .post .follow { background: #ffdf74; border: 1px solid #bb8b1b; color: #222; padding: 3px 7px; min-height: 23px; font-weight: bold; text-decoration: none; }
.watching > .post > footer { margin: 0; border-block: 1px solid #ccc; background: #eee; flex-wrap: wrap; }
.watching .comments { align-content: start; gap: 6px; }
.watching .comments::before, .watching .more-from > h3 {
  display: block; padding: 5px 7px; background: #e6ecf3; border-bottom: 1px solid #becddd;
  font: bold 14px Arial, sans-serif; color: #222; overflow-wrap: anywhere;
}
.watching .comments::before { content: "Comments"; }
.watching .comment { grid-template-columns: 28px minmax(0,1fr) auto; border-bottom: 1px dotted #aaa; padding: 6px 0; }
.watching .comment .by .who-wrote { color: #0033cc; font: bold 12px Arial, sans-serif; }
.watching .more-from { min-width: 0; padding: 0; margin-top: 12px; background: #f7f7f7; border: 1px solid #ccc; }
.watching .more-from .grid { display: block; padding: 0 8px; }
.watching .more-from .video-card { grid-template-columns: 92px minmax(0,1fr); gap: 9px; padding: 9px 0; }
.watching .more-from .video-card + .video-card { border-top: 1px dotted #aaa; }
.watching .more-from .words { padding: 0; height: auto; }
@media (min-width: 761px) {
  .column.watching:has(> .more-from) {
    display: grid; grid-template-columns: minmax(0,1fr) 258px; grid-template-rows: auto 1fr;
    align-items: start; column-gap: 14px;
  }
  .watching > .comments { grid-column: 1; min-width: 0; }
  .watching > .more-from { grid-area: 1 / 2 / 3; margin-top: 0; }
  .column.watching:not(:has(> .more-from)) { max-width: 590px; }
}
@media (max-width: 640px) {
  .shell > .social:has(.column.watch) > header { flex-wrap: wrap; padding: 6px 9px; gap: 4px; }
  .shell > .social:has(.column:is(.watch,.watching)) > header h2 { font-size: 17px; }
  .social:has(.column.watch) header .find-videos { order: 1; flex: 1 0 100%; }
  .social:has(.column.watch) > .places > * { padding-inline: 6px; }
  .column.watch > .grid { grid-template-columns: repeat(2,minmax(0,1fr)); padding: 8px; gap: 10px; }
  .watching .watch-player { margin: 0; }
}
/* Reply board */
.shell > .channels > header:has(> .title) { background: #369; min-height: 36px; }
.channels > header:has(> .title)::before, .channels > header:has(> .title)::after, .channels > header > .sky { display: none; }
.channels > header > .title { text-shadow: none; }
.channels .list { padding: 3px 5px; }
.category, .members h3 { background: #ffcc99; color: #803600; padding-left: 4px; font: bold 12px Arial, sans-serif; text-transform: none; letter-spacing: normal; }
.channels .channel > button:first-child, .member { min-height: 25px; color: var(--link); text-decoration: underline; }
.channel[data-on], .channel[data-on]:hover { background: #cfe1f8; box-shadow: none; }
.channel[data-on] > button:first-child { font-weight: bold; }
.shell > .chat, .chat .timeline, .chat .composer { background: var(--paper); color: var(--ink); }
.shell > .chat > header { background: #fed; color: #800000; border-bottom: 1px solid #d9bfb7; }
.shell > .chat > header h2 { font: bold 17px "Times New Roman", serif; }
.chat .rows, .chat .composer { font: 14px/1.3 "Times New Roman", serif; }
.chat .line > .row { padding: 4px 8px; margin: 3px 8px; background: var(--reply); grid-template-columns: 46px minmax(0,1fr); }
.chat .line > .row.follows { margin-top: -3px; }
:root .chat .head .name, .chat .name b { color: #117743 !important; font-weight: bold; }
.chat .head time { color: #800000; font: 12px "Times New Roman", serif; }
.chat .row[data-mentioned] { background: #f0c8b8; box-shadow: inset 2px 0 #a00; }
.chat .box { background: white; border: 1px solid #999; }
.post { margin: 8px 0; padding: 6px; border: 1px solid #bad1ec; background: #f4f8fc; }
.post > header { background: #d5e6fa; padding: 4px; }
.post .act::before { content: "["; }
.post .act::after { content: "]"; }
.post .act { font: 11px Verdana, sans-serif; min-height: 24px; }
.dialog, .card { border: 2px outset #ccd; box-shadow: none; background: white; }
.dialog .body > .who:has(> .avatar) { min-height: 72px; padding: 8px; color: black; text-shadow: none; background: #d5e6fa; }
.dialog .body > .who:has(> .avatar)::before, .dialog .body > .who:has(> .avatar)::after { display: none; }
.dialog .body > .who > p { text-shadow: none; }
`,
    Amber: () => ground('#b84d05', '#f8cf96'),
    Silver: () => ground('#f6f7f9', '#aeb5bf'),
    Verdant: () => ground('#062a0c', '#79d24f'),
    Sakura: () => ground('#5c0f35', '#ffb3d1'),
    Frostbite: () => ground('#040913', '#14304c') + snow('#f0f8ff'),
    Blizzard: () => ground('#f4f9fe', '#b7cde3') + snow('#78a8d7'),
    Foxy: () => ground('#fbf1e7', '#e3b896'),
    'Royal Neon': () => `
/* The cat looks out from behind the panels. */
.shell { background: url("data:image/webp;base64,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") right bottom / cover no-repeat, var(--bg); }
.shell > :is(.rail, .channels, .members, .chat, .social, .empty) { background-color: color-mix(in srgb, var(--panel) 84%, transparent); }
.channel:hover { background: linear-gradient(90deg, rgb(169 0 255 / 0.2), transparent); box-shadow: inset 2px 0 #ff00d9; }
h1, h2, h3 { text-shadow: 0 0 16px rgb(169 0 255 / 0.4); }
`,
    Nightfur: () => `${SOFT(8)}body { font-family: "Figtree", system-ui, sans-serif; }
h1, .shell > * > header h2, .dialog h2 { font-family: "Dela Gothic One", sans-serif !important; }
.shell { background: var(--bg); }
`,
    'Y2K Chatroom': () => `${SOFT(11)}body { font-family: "Nunito", system-ui, sans-serif; }
h1, .shell > * > header h2, .dialog h2 { font-family: "Nunito", sans-serif !important; font-weight: 700; }
.main:not(.danger) { background-image: linear-gradient(160deg, var(--accent), var(--glow)); }
.shell { background: var(--bg); }
`,
    Halloween: () => `
/* Something watches from the bottom of the rail. */
.spaces { background: url("data:image/svg+xml,%3Csvg%20xmlns%3D'http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg'%20viewBox%3D'0%200%2040%2016'%3E%3Cdefs%3E%3Cfilter%20id%3D'glow'%3E%3CfeGaussianBlur%20stdDeviation%3D'1.2'%2F%3E%3C%2Ffilter%3E%3C%2Fdefs%3E%0A%20%20%3Cg%20fill%3D'%23c6ff3d'%3E%0A%20%20%20%20%3Cg%20filter%3D'url(%23glow)'%20opacity%3D'0.8'%3E%3Cellipse%20cx%3D'12'%20cy%3D'8'%20rx%3D'5'%20ry%3D'3.4'%2F%3E%3Cellipse%20cx%3D'28'%20cy%3D'8'%20rx%3D'5'%20ry%3D'3.4'%2F%3E%3C%2Fg%3E%0A%20%20%20%20%3Cpath%20d%3D'M7.5%208Q12%203.6%2016.5%208Q12%2012.4%207.5%208zM23.5%208Q28%203.6%2032.5%208Q28%2012.4%2023.5%208z'%2F%3E%0A%20%20%20%20%3Canimate%20attributeName%3D'opacity'%20dur%3D'7s'%20repeatCount%3D'indefinite'%20values%3D'1%3B1%3B0%3B1%3B1%3B0%3B1'%20keyTimes%3D'0%3B0.6%3B0.62%3B0.64%3B0.8%3B0.82%3B1'%2F%3E%0A%20%20%3C%2Fg%3E%0A%20%20%3Cg%20fill%3D'%23050307'%3E%0A%20%20%20%20%3Cellipse%20cx%3D'12'%20cy%3D'8'%20rx%3D'0.9'%20ry%3D'3'%2F%3E%3Cellipse%20cx%3D'28'%20cy%3D'8'%20rx%3D'0.9'%20ry%3D'3'%2F%3E%0A%20%20%20%20%3CanimateTransform%20attributeName%3D'transform'%20type%3D'translate'%20dur%3D'9s'%20repeatCount%3D'indefinite'%20values%3D'0%200%3B0%200%3B-1.6%200%3B-1.6%200%3B1.6%200%3B1.6%200%3B0%200'%20keyTimes%3D'0%3B0.3%3B0.35%3B0.55%3B0.6%3B0.85%3B1'%2F%3E%0A%20%20%3C%2Fg%3E%3C%2Fsvg%3E") center bottom 10px / 36px no-repeat; }
/* A cobweb with its spider, and fog below. */
.shell > :is(.chat, .social) {
  background-image: url("data:image/svg+xml,%3Csvg%20xmlns%3D'http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg'%20viewBox%3D'0%200%2016%20130'%3E%3Cline%20x1%3D'8'%20y1%3D'0'%20x2%3D'8'%20y2%3D'20'%20stroke%3D'rgba(235%2C225%2C255%2C0.28)'%20stroke-width%3D'0.6'%3E%0A%20%20%20%20%3Canimate%20attributeName%3D'y2'%20values%3D'20%3B112%3B20'%20calcMode%3D'spline'%20keyTimes%3D'0%3B0.5%3B1'%20keySplines%3D'0.45%200%200.55%201%3B0.45%200%200.55%201'%20dur%3D'22s'%20repeatCount%3D'indefinite'%2F%3E%0A%20%20%3C%2Fline%3E%0A%20%20%3Cg%3E%0A%20%20%20%20%3CanimateTransform%20attributeName%3D'transform'%20type%3D'translate'%20values%3D'0%2020%3B0%20112%3B0%2020'%20calcMode%3D'spline'%20keyTimes%3D'0%3B0.5%3B1'%20keySplines%3D'0.45%200%200.55%201%3B0.45%200%200.55%201'%20dur%3D'22s'%20repeatCount%3D'indefinite'%2F%3E%0A%20%20%20%20%3Cpath%20fill%3D'none'%20stroke%3D'%23050307'%20stroke-width%3D'1'%20stroke-linecap%3D'round'%20d%3D'M5%203%201-1%200-5M5%205H0l-1%203M5%207l-4%203v4M11%203l4-4%201-4M11%205h5l1%203M11%207l4%203v4'%2F%3E%0A%20%20%20%20%3Cg%20fill%3D'%23050307'%3E%3Ccircle%20cx%3D'8'%20cy%3D'2.6'%20r%3D'2.6'%2F%3E%3Ccircle%20cx%3D'8'%20cy%3D'8.6'%20r%3D'4.2'%2F%3E%3C%2Fg%3E%0A%20%20%20%20%3Cg%20fill%3D'%23ff3b4e'%3E%3Ccircle%20cx%3D'7'%20cy%3D'2.2'%20r%3D'0.6'%2F%3E%3Ccircle%20cx%3D'9'%20cy%3D'2.2'%20r%3D'0.6'%2F%3E%3C%2Fg%3E%0A%20%20%3C%2Fg%3E%3C%2Fsvg%3E"), url("data:image/svg+xml,%3Csvg%20xmlns%3D'http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg'%20viewBox%3D'0%200%20120%20120'%3E%3Cpath%20fill%3D'none'%20stroke%3D'rgba(235%2C225%2C255%2C0.16)'%20stroke-width%3D'0.6'%20d%3D'M120%200L2%200M120%200L6.6%2032.5M120%200L21%2064.3M120%200L44.2%2090.4M120%200L75.8%20109.4M120%200L120%20118M104%200Q107.3%201.8%20104.6%204.4Q108.4%205.3%20106.6%208.7Q110.4%208.5%20109.7%2012.3Q113.4%2011%20114%2014.8Q117.6%2012.6%20120%2016M87%200Q93.9%203.7%2088.3%209.1Q96%2010.9%2092.3%2018Q100.2%2017.5%2098.8%2025.3Q106.4%2022.6%20107.6%2030.6Q115%2025.9%20120%2033M68%200Q78.8%205.8%2070%2014.3Q82.1%2017.3%2076.4%2028.3Q88.8%2027.6%2086.6%2039.8Q98.6%2035.7%20100.5%2048.2Q112.1%2040.8%20120%2052M47%200Q62.2%208.1%2049.8%2020.1Q66.9%2024.2%2058.8%2039.8Q76.3%2038.7%2073.1%2055.9Q89.9%2050.1%2092.7%2067.7Q108.9%2057.3%20120%2073M24%200Q43.9%2010.7%2027.7%2026.5Q50.1%2031.8%2039.5%2052.3Q62.5%2050.9%2058.3%2073.5Q80.4%2065.8%2084%2089Q105.3%2075.4%20120%2096'%2F%3E%3C%2Fsvg%3E"), radial-gradient(120% 38% at 50% 112%, rgb(165 108 255 / 0.16), transparent 70%);
  background-position: right 72px top 52px, right top 52px, center; background-size: 16px 130px, 220px, cover; background-repeat: no-repeat;
}
/* A lantern with a cat's face where a channel starts, and a cat under the moon at home. */
.start::before { content: ""; display: block; width: 72px; height: 72px; margin-bottom: 10px; background: url("data:image/svg+xml,%3Csvg%20xmlns%3D'http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg'%20viewBox%3D'0%200%2064%2064'%3E%3Cpath%20d%3D'M30%2014c0-5%202-8%206-10l2%203c-3%201-4%204-4%207z'%20fill%3D'%233f6b22'%2F%3E%0A%20%20%3Cellipse%20cx%3D'21'%20cy%3D'37'%20rx%3D'14'%20ry%3D'20'%20fill%3D'%23e8600c'%2F%3E%0A%20%20%3Cellipse%20cx%3D'43'%20cy%3D'37'%20rx%3D'14'%20ry%3D'20'%20fill%3D'%23e8600c'%2F%3E%0A%20%20%3Cellipse%20cx%3D'32'%20cy%3D'37'%20rx%3D'13'%20ry%3D'22'%20fill%3D'%23ff7518'%2F%3E%0A%20%20%3Cg%20fill%3D'%23ffd84a'%20stroke%3D'%23ffd84a'%20stroke-linecap%3D'round'%3E%0A%20%20%20%20%3Cpath%20stroke%3D'none'%20d%3D'M15%2031q7-8%2013%200q-6%205-13%200zM36%2031q7-8%2013%200q-7%205-13%200zM29.5%2038h5l-2.5%203z'%2F%3E%0A%20%20%20%20%3Cpath%20fill%3D'none'%20stroke-width%3D'1.6'%20d%3D'M26%2044q3%203%206%200q3%203%206%200M12%2039l9%202M12%2044l9-1M52%2039l-9%202M52%2044l-9-1'%2F%3E%0A%20%20%20%20%3Canimate%20attributeName%3D'opacity'%20dur%3D'1.7s'%20repeatCount%3D'indefinite'%20values%3D'1%3B0.72%3B0.95%3B0.66%3B1'%2F%3E%0A%20%20%3C%2Fg%3E%0A%20%20%3Cg%20fill%3D'%235a2a06'%3E%3Cellipse%20cx%3D'21.5'%20cy%3D'30'%20rx%3D'0.9'%20ry%3D'2.6'%2F%3E%3Cellipse%20cx%3D'42.5'%20cy%3D'30'%20rx%3D'0.9'%20ry%3D'2.6'%2F%3E%3C%2Fg%3E%3C%2Fsvg%3E") center / contain no-repeat; }
.home .column::before { background-image: url("data:image/svg+xml,%3Csvg%20xmlns%3D'http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg'%20viewBox%3D'0%200%20100%20100'%3E%3Cdefs%3E%3CradialGradient%20id%3D'moon'%20cx%3D'0.42'%20cy%3D'0.38'%3E%3Cstop%20offset%3D'0'%20stop-color%3D'%23ffe6b0'%2F%3E%3Cstop%20offset%3D'1'%20stop-color%3D'%23f59a3c'%2F%3E%3C%2FradialGradient%3E%3C%2Fdefs%3E%0A%20%20%3Ccircle%20cx%3D'50'%20cy%3D'42'%20r%3D'30'%20fill%3D'url(%23moon)'%2F%3E%0A%20%20%3Cg%20fill%3D'%23d9782a'%20opacity%3D'0.35'%3E%3Ccircle%20cx%3D'38'%20cy%3D'30'%20r%3D'5'%2F%3E%3Ccircle%20cx%3D'63'%20cy%3D'38'%20r%3D'3.5'%2F%3E%3Ccircle%20cx%3D'56'%20cy%3D'22'%20r%3D'2.5'%2F%3E%3C%2Fg%3E%0A%20%20%0A%20%20%3Cg%20transform%3D'translate(30%2020)%20scale(0.45)'%20fill%3D'%23050307'%3E%0A%20%20%20%20%3Cpath%3E%0A%20%20%20%20%20%20%3Canimate%20attributeName%3D'd'%20dur%3D'0.36s'%20begin%3D'0s'%20repeatCount%3D'indefinite'%0A%20%20%20%20%20%20%20%20values%3D'M-12-6Q-8%202-3%201L0%203%203%201Q8%202%2012-6Q9%204%200%207Q-9%204-12-6z%3BM-12%206Q-8%202-3%201L0%203%203%201Q8%202%2012%206Q9%204%200%207Q-9%204-12%206z%3BM-12-6Q-8%202-3%201L0%203%203%201Q8%202%2012-6Q9%204%200%207Q-9%204-12-6z'%2F%3E%0A%20%20%20%20%3C%2Fpath%3E%0A%20%20%20%20%3Cpath%20d%3D'M-2%201.5-2.2-1.5-.8.4h1.6l1.4-1.9L2%201.5%200%204z'%2F%3E%0A%20%20%3C%2Fg%3E%0A%20%20%3Cg%20transform%3D'translate(72%2026)%20scale(0.35)'%20fill%3D'%23050307'%3E%0A%20%20%20%20%3Cpath%3E%0A%20%20%20%20%20%20%3Canimate%20attributeName%3D'd'%20dur%3D'0.36s'%20begin%3D'0.12s'%20repeatCount%3D'indefinite'%0A%20%20%20%20%20%20%20%20values%3D'M-12-6Q-8%202-3%201L0%203%203%201Q8%202%2012-6Q9%204%200%207Q-9%204-12-6z%3BM-12%206Q-8%202-3%201L0%203%203%201Q8%202%2012%206Q9%204%200%207Q-9%204-12%206z%3BM-12-6Q-8%202-3%201L0%203%203%201Q8%202%2012-6Q9%204%200%207Q-9%204-12-6z'%2F%3E%0A%20%20%20%20%3C%2Fpath%3E%0A%20%20%20%20%3Cpath%20d%3D'M-2%201.5-2.2-1.5-.8.4h1.6l1.4-1.9L2%201.5%200%204z'%2F%3E%0A%20%20%3C%2Fg%3E%0A%20%20%3Cpath%20d%3D'M0%20100V96Q50%2088%20100%2096v4z'%20fill%3D'%23050307'%2F%3E%0A%20%20%3Cg%20transform%3D'translate(19%2052)%20scale(1.1)'%3E%0A%20%20%3Cg%20fill%3D'%23050307'%3E%0A%20%20%20%20%3Cpath%20d%3D'M15.6%2012%2015%202l6.5%205.5zM32.4%2012%2033%202l-6.5%205.5z'%2F%3E%0A%20%20%20%20%3Ccircle%20cx%3D'24'%20cy%3D'15'%20r%3D'9'%2F%3E%0A%20%20%20%20%3Cpath%20d%3D'M18%2020c-6%205-8%2014-7%2024h26c1-10-1-19-7-24z'%2F%3E%0A%20%20%3C%2Fg%3E%0A%20%20%3Cpath%20fill%3D'none'%20stroke%3D'%23050307'%20stroke-width%3D'3.5'%20stroke-linecap%3D'round'%20d%3D'M35%2042c9%201%2013-3%2012-10s3-9%206-7'%3E%0A%20%20%20%20%3Canimate%20attributeName%3D'd'%20dur%3D'4s'%20repeatCount%3D'indefinite'%0A%20%20%20%20%20%20values%3D'M35%2042c9%201%2013-3%2012-10s3-9%206-7%3BM35%2042c9%201%2013-3%2014-10s0-10%203-10%3BM35%2042c9%201%2013-3%2012-10s3-9%206-7'%2F%3E%0A%20%20%3C%2Fpath%3E%0A%20%20%0A%20%20%3Cg%20fill%3D'%23c6ff3d'%3E%0A%20%20%20%20%3Cellipse%20cx%3D'20.4'%20cy%3D'15'%20rx%3D'2.3'%20ry%3D'2.4'%3E%3Canimate%20attributeName%3D'ry'%20dur%3D'5s'%20repeatCount%3D'indefinite'%20values%3D'2.4%3B2.4%3B0.2%3B2.4'%20keyTimes%3D'0%3B0.9%3B0.95%3B1'%2F%3E%3C%2Fellipse%3E%3Cellipse%20cx%3D'27.6'%20cy%3D'15'%20rx%3D'2.3'%20ry%3D'2.4'%3E%3Canimate%20attributeName%3D'ry'%20dur%3D'5s'%20repeatCount%3D'indefinite'%20values%3D'2.4%3B2.4%3B0.2%3B2.4'%20keyTimes%3D'0%3B0.9%3B0.95%3B1'%2F%3E%3C%2Fellipse%3E%0A%20%20%3C%2Fg%3E%0A%20%20%3Cg%20fill%3D'%23050307'%3E%3Cellipse%20cx%3D'20.4'%20cy%3D'15'%20rx%3D'0.7'%20ry%3D'1.9'%2F%3E%3Cellipse%20cx%3D'27.6'%20cy%3D'15'%20rx%3D'0.7'%20ry%3D'1.9'%2F%3E%3C%2Fg%3E%3C%2Fg%3E%3C%2Fsvg%3E"); background-position: 92% center; background-size: auto 92%; background-color: #0b0710; content: "Happy Halloween"; color: #ffa04d; }
/* Bats now and then. */
.shell::after {
  content: ""; position: fixed; z-index: 3; top: 12vh; left: 0; width: 90px; height: 40px; pointer-events: none;
  background: url("data:image/svg+xml,%3Csvg%20xmlns%3D'http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg'%20viewBox%3D'0%200%2090%2040'%3E%0A%20%20%3Cg%20transform%3D'translate(14%2022)%20scale(0.9)'%20fill%3D'%23050307'%3E%0A%20%20%20%20%3Cpath%3E%0A%20%20%20%20%20%20%3Canimate%20attributeName%3D'd'%20dur%3D'0.36s'%20begin%3D'0s'%20repeatCount%3D'indefinite'%0A%20%20%20%20%20%20%20%20values%3D'M-12-6Q-8%202-3%201L0%203%203%201Q8%202%2012-6Q9%204%200%207Q-9%204-12-6z%3BM-12%206Q-8%202-3%201L0%203%203%201Q8%202%2012%206Q9%204%200%207Q-9%204-12%206z%3BM-12-6Q-8%202-3%201L0%203%203%201Q8%202%2012-6Q9%204%200%207Q-9%204-12-6z'%2F%3E%0A%20%20%20%20%3C%2Fpath%3E%0A%20%20%20%20%3Cpath%20d%3D'M-2%201.5-2.2-1.5-.8.4h1.6l1.4-1.9L2%201.5%200%204z'%2F%3E%0A%20%20%3C%2Fg%3E%0A%20%20%3Cg%20transform%3D'translate(46%2010)%20scale(1)'%20fill%3D'%23050307'%3E%0A%20%20%20%20%3Cpath%3E%0A%20%20%20%20%20%20%3Canimate%20attributeName%3D'd'%20dur%3D'0.36s'%20begin%3D'0.1s'%20repeatCount%3D'indefinite'%0A%20%20%20%20%20%20%20%20values%3D'M-12-6Q-8%202-3%201L0%203%203%201Q8%202%2012-6Q9%204%200%207Q-9%204-12-6z%3BM-12%206Q-8%202-3%201L0%203%203%201Q8%202%2012%206Q9%204%200%207Q-9%204-12%206z%3BM-12-6Q-8%202-3%201L0%203%203%201Q8%202%2012-6Q9%204%200%207Q-9%204-12-6z'%2F%3E%0A%20%20%20%20%3C%2Fpath%3E%0A%20%20%20%20%3Cpath%20d%3D'M-2%201.5-2.2-1.5-.8.4h1.6l1.4-1.9L2%201.5%200%204z'%2F%3E%0A%20%20%3C%2Fg%3E%0A%20%20%3Cg%20transform%3D'translate(74%2028)%20scale(0.7)'%20fill%3D'%23050307'%3E%0A%20%20%20%20%3Cpath%3E%0A%20%20%20%20%20%20%3Canimate%20attributeName%3D'd'%20dur%3D'0.36s'%20begin%3D'0.22s'%20repeatCount%3D'indefinite'%0A%20%20%20%20%20%20%20%20values%3D'M-12-6Q-8%202-3%201L0%203%203%201Q8%202%2012-6Q9%204%200%207Q-9%204-12-6z%3BM-12%206Q-8%202-3%201L0%203%203%201Q8%202%2012%206Q9%204%200%207Q-9%204-12%206z%3BM-12-6Q-8%202-3%201L0%203%203%201Q8%202%2012-6Q9%204%200%207Q-9%204-12-6z'%2F%3E%0A%20%20%20%20%3C%2Fpath%3E%0A%20%20%20%20%3Cpath%20d%3D'M-2%201.5-2.2-1.5-.8.4h1.6l1.4-1.9L2%201.5%200%204z'%2F%3E%0A%20%20%3C%2Fg%3E%3C%2Fsvg%3E") center / contain no-repeat; transform: translateX(-140px); animation: bats 32s linear 6s infinite;
}
@keyframes bats { 0% { transform: translate(-140px, 0); } 6% { transform: translate(28vw, -5vh); } 12% { transform: translate(55vw, 4vh); } 18% { transform: translate(80vw, -3vh); } 24%, 100% { transform: translate(calc(100vw + 140px), -8vh); } }
h1, .shell > * > header h2 { font-family: "Dela Gothic One", sans-serif !important; }
`,
  };

  const write = ([name, light, colours]) => {
    const all = colours.split(' | ');
    const lines = NAMES.map((name, at) => `  --${name}: ${all[at]};`).join('\n');
    return `/* ${name} */
:root {
  color-scheme: ${light ? 'light' : 'dark'};
${lines}
  --high: color-mix(in srgb, var(--raised) 86%, var(--text));
  --spark: var(--glow);
}
${EXTRA[name]?.() ?? ''}`;
  };
  const list = () => [
    { name: 'Mine', one: '#0c0916', two: '#d4ebff', css: '' },
    ...COLOURS.map((theme) => { const all = theme[2].split(' | '); return { name: theme[0], one: all[1], two: all[8], css: write(theme) }; }),
  ];

  // --- What a look may not do -------------------------------------------------------------------------------
  // People put on looks that others made. CSS runs nothing, but a rule that goes by what an attribute holds could
  // tell another server what is on the page, one letter at a time. So a rule that compares an attribute's value is left out,
  // unless that attribute only says how something looks or what part of the app it is.
  const HARMLESS = /^(data-nu-(?!event-id$|link$)[a-z-]+|data-(accent|density|drawing|large|last|first|look|mentioned|on|out|own|quiet|sending|speaking|state|theme|unread)|class|role|type|dir|lang|aria-(selected|expanded|current|pressed|checked|disabled|hidden|busy|invalid|orientation|sort))$/i;
  const reads = (selector) => [...selector.matchAll(/\[\s*(?:[\w*-]*\|(?!=))?((?:[\w-]|\\.)+)\s*[~|^$*]?=/g)].some(([, name]) => !HARMLESS.test(name));
  const prune = (list, left) => {
    for (let at = list.cssRules.length - 1; at >= 0; at--) {
      const rule = list.cssRules[at];
      const selector = rule.selectorText ?? (rule.start !== undefined || rule.end !== undefined ? `${rule.start ?? ''} ${rule.end ?? ''}` : '');
      if (selector && reads(selector)) {
        left.unshift(selector.length > 120 ? `${selector.slice(0, 117)}…` : selector);
        list.deleteRule(at);
      } else if (rule.cssRules && rule.deleteRule) prune(rule, left);
    }
  };

  // --- Looks made for the old app ---------------------------------------------------------------------------
  const OLD = {
    side: 'color-bg-app', bg: 'color-bg-secondary', panel: 'color-bg-primary', raised: 'color-bg-tertiary', line: 'color-border', text: 'color-text-primary', soft: 'color-text-secondary', faint: 'color-text-muted',
    accent: 'color-accent', 'on-accent': 'color-on-accent', glow: 'color-accent-2', spark: 'color-accent-2', danger: 'color-danger', success: 'color-success', warning: 'color-warning', mono: 'font-mono', cut: 'clip-cut',
  };
  const adapt = (css) => {
    const has = (name) => new RegExp(`--nu-${name}\\s*:`).test(css);
    const lines = Object.entries(OLD).filter(([, old]) => has(old)).map(([now, old]) => `--${now}: var(--nu-${old});`);
    if (has('color-bg-tertiary')) lines.push('--high: color-mix(in srgb, var(--raised) 86%, var(--text));');
    if (has('color-scheme')) lines.push('color-scheme: var(--nu-color-scheme);');
    const font = has('font-body') ? 'body { font-family: var(--nu-font-body); }' : '';
    return lines.length || font ? `:root { ${lines.join(' ')} } ${font}\n${css}` : css;
  };

  /** The look as it can be put on, and the rules that were left out of it. */
  const clean = (css) => {
    const sheet = new CSSStyleSheet();
    sheet.replaceSync(adapt(css));
    const left = [];
    prune(sheet, left);
    return { css: [...sheet.cssRules].map((rule) => rule.cssText).join('\n'), left };
  };
  return { list, clean };
})();
