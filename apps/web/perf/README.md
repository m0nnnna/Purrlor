# Speed tests

Measures the current app on a big account, for the rebuild's speed targets (task R1 of the Claude
Docs doc "Purrlor: the Rust rebuild"). From `apps/web`, with Docker running:

```bash
npm run e2e:homeserver   # an empty test homeserver; also wipes the last seed
npx vite build
node perf/seed.mjs       # about 2 minutes; BIG=5000 for a quicker one
node perf/baseline.mjs   # about 2 minutes; or name some of firstVisit session catchUp feed scroll
```

Run it with nothing else busy. The seed is 50 Spaces, 500 channels, 100 people with posts, and one
channel of 20,000 messages. `seed.json` holds the test accounts and isn't committed.

Chromium runs headless, so pages are drawn without the graphics card: compare frame rates only with
others from the same script. The server is on the same machine, so times leave out the internet,
except `firstVisit`, which imitates a mid-range phone on 4G.
