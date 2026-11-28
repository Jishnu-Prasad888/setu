# Contributing

Read `docs/ARCHITECTURE.md` and the ADRs before changing the architecture. The rules that matter most:

1. Never replace the compositor's native display configuration with an app-owned mirror/extend mode.
2. No compositor-specific dependencies in the common crates (`bridge-*`). They belong in `compositor-<name>` crates.
3. The Android app must not know compositor names.
4. No MTP. ADB is for development only and never a runtime requirement.
5. Every queue in the video path is bounded, and its depth is documented in `docs/VIDEO_PIPELINE.md`.
6. Measure before claiming a performance improvement.
7. A backend counts as supported only after it passes the compatibility matrix in `docs/TESTING.md`. Compiling is not enough.
8. If virtual-output creation fails, report it. Never silently fall back to screen mirroring.
9. Never change the user's display layout without an explicit user action.
10. Any expensive-to-reverse decision gets an ADR (`docs/ADR/TEMPLATE.md`).

Keep branches small and commits reviewable. Run `cargo test --workspace` and `cargo clippy --workspace` before pushing.
