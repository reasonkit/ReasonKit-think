# Dependency audit policy

CI runs plain `cargo audit`. Vulnerability advisories fail the gate; warnings
remain visible in the log without making every pull request permanently red.

After the dependency lock refresh, 8 transitive warnings remain isolated to the
`reasonkit-mem` subtree:

| Package | Current signal | Path through `reasonkit-mem` |
| --- | --- | --- |
| `atomic-polyfill 1.0.3` | unmaintained | `postcard` → `heapless` |
| `fxhash 0.2.1` | unmaintained | `sled` |
| `instant 0.1.13` | unmaintained | `sled` → `parking_lot` |
| `rustls-pemfile 2.2.0` | unmaintained | `qdrant-client` → `tonic` |
| `lru 0.12.5` | two unsound advisories | `tantivy` |
| `memmap2 0.9.10` | unsound advisory | `tantivy` |
| `spin 0.9.8` | yanked | `postcard` → `heapless` |

These warnings are not ignored. `reasonkit-mem` is scheduled to move behind an
explicit experimental boundary or be removed from the default build until its
dependency graph is clean. Once those warnings are eliminated, strengthen the
gate to deny unsound and yanked advisories as well.
