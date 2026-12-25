# Contributing to GPUI

Thank you for helping us make GPUI better!

## Before you start

- **Discuss features with us before you start writing code for them**.
  If there isn't a GitHub issue with maintainer confirmation that we want it, start a [GitHub discussion](https://github.com/zed-industries/gpui/discussions), not a PR or a new issue.
  This especially applies to changes to GPUI's public API.
  - Before proposing a larger feature, read the [GPUI Feature Process](./docs/feature-process.md) for the context, integration points, and design decisions to cover.

All activity in GPUI forums is subject to our [Code of Conduct](https://zed.dev/code-of-conduct).

### Things we will (probably) not merge

There are few hard-and-fast rules, but we typically don't merge:

- **Public API changes without prior discussion** involving GPUI maintainers.
- **Features whose complexity outweighs their benefit**, in our judgement, for the number of people who would use them.
- **Giant refactorings.**
- **Non-trivial changes without tests.**
- **Style-only code changes that don't alter library behavior.** Reducing allocations, removing `.unwrap()`s, and fixing typos are welcome; making code "more readable" alone may not be.
- **LLM-generated work the author doesn't understand.**

### We love PRs that...

- **Fix or extend the docs and examples.**
- **Fix bugs**, especially those with confirmed reproduction steps.
- **Make existing features work for more people** through small enhancements, such as improvements to platform support, accessibility, or input handling.
- **Build features we've explicitly invited contributions for.**

## AI Policy

We welcome the use of LLMs for coding, but we hold a high bar for all contributions, and **we expect a human in the loop who genuinely understands the work an LLM produces** on their behalf.

For that reason, we **don't accept contributions from autonomous agents**. Pull requests that appear to violate this may be closed without notice.

**Don't rely on LLMs to write the whole thing for you when communicating with the maintainers** (meaning replies to comments, PR descriptions, and alike). The readers are humans, and we'd like to hear from you, not from a model (we have models at home).

If you're a non-native English speaker using an LLM to thoroughly edit or translate your messages to the maintainers, we'd encourage you to **put the machine translation in a quote block and include the original text in your native language after it**.

If you think it's helpful/necessary to **share context from a chat with an LLM**, please put the **relevant part of it** in a quote block (e.g., using `>`), **disclose it as AI-generated**, and add your own commentary explaining **why it's relevant and what you take from it**.

This policy was adapted from [ripgrep's AI policy](https://github.com/BurntSushi/ripgrep/blob/f0cec341ab95c25c691ad3d5754d4bd9eedde21f/AI_POLICY.md).

## Sending changes

**Build GPUI locally and run an example that exercises your changes, then manually test them before opening a PR.** Follow the [platform setup](./docs/src/installation.md#system-dependencies), [source checkout](./docs/src/quick-start.md#from-source), and [testing](./docs/src/concepts/testing.md) guides.

When preparing your PR:

- **Review your own work**, including any AI-assisted code. Follow the [pull request template](./.github/pull_request_template.md) for testing details and the self-review checklist.
- **For visual changes, attach screenshots or a video.** For non-visual improvements and changes, include benchmarks or other artifacts produced when testing.
- **Add a release notes entry** to [`RELEASE_NOTES.md`](./RELEASE_NOTES.md) for any change an application using GPUI could notice: public API changes, behavior changes, observable bug fixes, and platform support. CI, tests, examples, internal refactoring, and docs don't need one.
- **Keep each PR about one thing**, leaving unrelated features and refactoring for another PR.
- **Sign the [Contributor License Agreement](https://zed.dev/cla)** so that your contribution can be merged.

### Pull request titles

We squash-merge pull requests, so the PR title becomes the commit subject on `main`.

- **When the change has a clear focus, prefix the title with the crate or directory it centers on**, spelled exactly like its directory: `gpui_platform_windows:`, `gpui_macros:`, `sum_tree:` for `crates/`, and `docs:` or `website:` for those directories.
- **Use the primary crate even when supporting files change alongside it**, such as another crate it calls into, `Cargo.lock`, tests, examples, or `RELEASE_NOTES.md`. For example, `gpui_macros: Route Criterion through gpui's private re-exports` also touched `gpui`.
- **Use `ci:`** for changes to `.github/`, including workflows, actions, and their scripts.
- **Leave out the prefix when the change is cross-cutting** and has no single focus, such as a rename across many crates, a dependency bump, or root-level tooling. For example: `` Rename `ZED_` environment variables to `GPUI_` ``, `Drop dependency patches and document them as optional`.
- **After the prefix, write an imperative, sentence-case description with no trailing period.** Put identifiers, types, and commands in backticks: `` gpui: Count app-level action handlers in `Window::is_action_available` ``.

**Opening a PR does not guarantee a merge.** We may decline a change that doesn't fit GPUI's direction or quality standards, even after you've put work into it. Confirming interest early and following this guide give your PR the best chance.

**Pinging maintainers by username or emailing them does not raise your PR's priority**; it takes time away from review.
