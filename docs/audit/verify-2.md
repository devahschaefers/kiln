# verify-2: independent check of extract-2 (baaa5f5)

main merged in: already up to date. Verdict: MERGE (nits below are follow-ups, not blockers).

| Check | Result |
|---|---|
| crates build / test / clippy -D warnings | pass / kiln-core 8, kiln-ui 13 / 0 |
| Flint build (screenshots) / test / clippy | 0 warnings / 329 passed / 0 |
| Markify build / test / clippy | 1 warning (SearchScope::route, pre-existing) / 407 + 3 ignored / 0 |
| baseline.sh | 16/16 identical (runs/20261206-021441) |
| own renders vs a main build | Markify empty-library outline "Search" at zoom x2 steps, rest and hover; Library "Search your library / Search Spotify" text_actions at zoom x3 steps: all identical |
| Flint enabled Send (rest + hover) | not rendered (xdotool typing doesn't reach the editor headless); checked by reading |

Follow-ups: docs/theme-api.md doesn't describe the deviations; Hearth's ghost look is unused
config (pill_button still draws itself) and outline_button no longer follows pill_button;
disabled glyph ignores Disabled::Paint.icon; hover is set even when empty.
