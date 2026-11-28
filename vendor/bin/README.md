# Vendored engine binaries

These are runtime binaries, not source. The bundle script prefers them over /tmp build trees.

## Provenance

| file | version | source | sha256 |
|---|---|---|---|
| dimcode | dimcode 0.1.0-alpha.29-source+5ce5a580 | Dima commit `5ce5a58062a43aac38f226cd2a8410818e32c1ca` (source checkout had a dirty, incomplete tree; binary copied from the previously built `dist/HIQ.app`) | `682731a4a896cec6a7f066720577e5fabf83dccbc2f627027b2cf708a882ee67` |
| agent-desktop | agent-desktop 1.3.1 | agent-desktop commit `ce2ddf07226346818de2a1c6bae9869cfad142df` | `09e14c2e92c8b29f70c76c005767318e631cdc98a06c06021a49219b34a0d6bb` |
| agent-desktop-macos-helper | `97a7ea2bc218637c` | same agent-desktop release | `97a7ea2bc218637c00680592aed1d418d4f330c291fa245b39cc2869e4e03bf8` |

Refresh by building the pinned source and replacing these files, then update this table.
