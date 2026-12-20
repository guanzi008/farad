# `keys/` — release-signing trust store

<sub><a href="../README.md">← Back to Farad</a></sub>

[`trusted-keys.json`](trusted-keys.json) lists the **public** LMS-Ascon keys that `./farad xfw verify` and `./farad upgrade` accept for signed `.xfw` releases, each scoped to release channels (`stable`, `beta`, `nightly`) and revocable.

```bash
./farad xfw trust add --key-file <key.json> --channels stable,beta,nightly
./farad xfw verify target/dist/farad-*.xfw --trust-store keys/trusted-keys.json
```

Private keys are never committed. CI signs releases with keys held in repository secrets.
