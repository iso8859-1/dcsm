# Test corpus

Put `.miz` files here (any subfolder) to run the round-trip tests against real missions.
The files are git-ignored: missions may contain third-party content.

```
cargo test -p dcs-miz --test corpus -- --nocapture
```

Set `DCSM_CORPUS` to use a different directory, e.g. your `Saved Games\DCS\Missions`.
