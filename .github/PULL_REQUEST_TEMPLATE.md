<!-- One bug or one feature for each pull request. CONTRIBUTING.md has the commands and the rules. -->

## What changes

<!-- For the person who uses the browser. Why, and "Closes #…" if there is an issue. -->

## Type

- [ ] Bug fix
- [ ] New feature or setting
- [ ] Less memory or faster
- [ ] Interface only
- [ ] Translation
- [ ] Documentation, packaging or CI

## Tried on

<!-- Run the browser, not only the tests. Say what you did, and what you couldn't try. -->

- [ ] Windows
- [ ] Linux (X11 / Wayland)
- [ ] macOS

## Checks

- [ ] `cargo clippy --all-targets -- -D warnings`
- [ ] `cargo test`
- [ ] On Windows, both again with `--features store`, if the change touches updates, installing or `cfg(feature = "store")`
- [ ] Every new text is in `en`, `pt-BR`, `fr`, `ru`, `tr` and `hi`, or there is no new text
- [ ] A new command for a page is in the narrowest group of `src/ipc.rs`, with a test, or there is none
- [ ] `design.md` and `README.md` still say the truth

## Memory

<!-- Numbers before and after, with the method (see "Memory" in CONTRIBUTING.md), or why it can't change. -->

## Pictures

<!-- For changes that can be seen: before and after, in a dark and a light theme. -->
