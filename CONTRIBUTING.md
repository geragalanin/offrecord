# Contributing

Thanks for your interest in Offrecord.

- Everything in the repository (code, comments, UI text, docs, commit messages)
  is written in English.
- Rust: `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo test --workspace`.
- TypeScript: `bun run lint`, `bun run typecheck`, `bun run test`.
- Keep the product local-first: no telemetry, no servers of our own, API keys
  only in the OS keychain.
- UI follows the design rules in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md#ui):
  flat, no shadows or gradients, monochrome accent, light and dark themes.
- Third-party UI code must be MIT-compatible (for UI Stacks, free components only).
