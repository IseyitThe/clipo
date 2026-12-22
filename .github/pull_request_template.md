## Summary

What does this change and why?

## How was it tested?

- Windows version tested on:
- Scaling tested (100% / 125% / multi-monitor):
- Steps checked in the release build:

## Checklist

- [ ] Focused change, no unrelated edits
- [ ] `cargo test --release --locked` passes
- [ ] `cargo test --release --locked --manifest-path installer/Cargo.toml` passes (or not affected)
- [ ] Builds with no compiler warnings
- [ ] Checked the real release build for UI changes
- [ ] Updated `locales/en.json` and `locales/tr.json` together for text changes
- [ ] Added a line under `[Unreleased]` in `CHANGELOG.md` if behavior changed
- [ ] Updated `README.md`, `README.tr.md` or `CONTRIBUTING.md` if needed
