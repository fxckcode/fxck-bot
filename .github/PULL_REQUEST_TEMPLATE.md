## Summary

<!-- What changed and why? Keep the scope focused. -->

## Related issue

<!-- Link an issue when one exists. -->

## Security and privacy

<!-- Describe changes to permissions, secrets, untrusted input, stored data, or external model providers. Write "No change" when applicable. -->

## Verification

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --locked --all-targets -- -D warnings`
- [ ] `cargo test --locked`
- [ ] Redis integration tests, when relevant
- [ ] `docker build .`, when relevant
- [ ] Documentation and `.env.example` updated, when relevant

## Limitations

<!-- List checks not run, known limitations, or follow-up work. -->