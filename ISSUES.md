# Issues

Defects found while building Markify. Strike an item through (with the fixing commit) instead of deleting it.

- **Spotify refuses audio keys for this account** (live layer, 2026-12-05). Every audio-key request from librespot 0.8 gets "error audio key 0 1", for every track, file format and retry, so no Spotify audio can be decrypted and nothing plays. This is server-side and matches librespot#1649 (open; Spotify is phasing out that key path). PR #1763's retries don't help with code 1. Mitigation in 488c73a: the live player checks one key before loading, then reports a clear error and stays on the track instead of downloading every file and skipping through the queue. Library, search and artwork are unaffected. Not fixed.
- **The public Web API answers 429 around the clock** with librespot's shared client id (Retry-After about 59 s on every call), so the live layer doesn't use it. Data comes from spclient and pathfinder instead (see `crates/markify-core/src/api/mod.rs`). Not a Markify bug; recorded so nobody switches back to the Web API.
