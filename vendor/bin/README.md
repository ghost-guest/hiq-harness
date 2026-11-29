# Vendored engine binaries

These are runtime binaries, not source. The bundle script prefers them over /tmp build trees.

## Provenance

| file | version | source | sha256 |
|---|---|---|---|
| dimcode | dimcode 0.1.0-alpha.30 | `arcships/dim` GitHub release `v0.1.0-alpha.30`, `dimcode-darwin-arm64-0.1.0-alpha.30.tar.gz` (commit `e5007486934c27b9eca62b8684a077c7148834d5`) | `33b4be4cc6948894e6ff3b0c0c12836219eaa359cbccb688a5dff5cae190bd54` |
| agent-desktop | agent-desktop 1.3.1 | agent-desktop commit `ce2ddf07226346818de2a1c6bae9869cfad142df` | `09e14c2e92c8b29f70c76c005767318e631cdc98a06c06021a49219b34a0d6bb` |
| agent-desktop-macos-helper | `97a7ea2bc218637c` | same agent-desktop release | `97a7ea2bc218637c00680592aed1d418d4f330c291fa245b39cc2869e4e03bf8` |
| xerj | xerj v1.0.0-rc.105 | `xerj-org/xerj` GitHub release `v1.0.0-rc.105`, `aarch64-apple-darwin` (Apache-2.0 engine; release binary also contains proprietary Query-1 model crates) | `91fbc6aa4b2b399cb47c2d7a6db95bf6dc476b88ad965eba10c56ee4963a82e1` |
| rtk | rtk 1.2.1 (`rtk-oss`) | `rtk-ai/rtk` GitHub release `v1.2.1`, `rtk-oss-aarch64-apple-darwin.tar.gz` (Apache-2.0 only; no BUSL compression engine) | `5a37e5e8e016b559597024900e7b21cff7a0015aa189ac6ac80d461cbb4be65b` (archive) |
| beacon | agent-beacon 1.3.68 | `Asymptote-Labs/agent-beacon` GitHub release `v1.3.68`, `beacon_1.3.68_darwin_arm64.tar.gz` (MIT) | `70a3144a9477c4c3abef39322d8713518d60a9c464598b495507d3e3aa3ae606` (archive) |
| beacon-hooks | agent-beacon 1.3.68 | same release archive; upstream Pi-family hook writer (MIT) | `70a3144a9477c4c3abef39322d8713518d60a9c464598b495507d3e3aa3ae606` (archive) |

Refresh by building the pinned source and replacing these files, then update this table.
