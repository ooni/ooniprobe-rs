These files are copied from userauth
(`ooniauth-core/tests/fixtures/`, commit `9fe8a0d`). They contain test-only
keys, not real ones.

- `legacy-server.bincode`: a test server's saved state, including its secret key.
- `legacy-credential.bincode`: a credential issued by that server and saved in
  the old (CMZ 0.2) format, as apps stored it before the upgrade.

See the userauth fixtures README for how they were generated.
