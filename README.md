# spk

spk is the package manager of SmechOS. It manages RPM packages: libsolv solves
dependencies, `rpm` installs and removes them.

```
spk install kate          # install, with what it needs
spk remove kate           # remove, with what needs it
spk upgrade               # upgrade everything (or: spk upgrade <pkg>...)
spk search editor         # search names and summaries
spk info kate             # details of a package
spk list [available|all]  # installed packages (default)
spk update                # refresh repository metadata
spk clean                 # delete downloaded packages
```

Options: `-y` (no questions), `-n` (show only), `-C` (use cached metadata).
`SPK_ROOT=/mnt/target spk install ...` installs into another root.

## Channels

A system follows one channel:

| Channel           | Repositories                          |
| ----------------- | ------------------------------------- |
| `rolling`         | `rolling`, `rolling-nonfree`          |
| `rolling-testing` | `rolling-testing`, `rolling-testing-nonfree` |

`spk channel` shows it, `spk channel rolling-testing` switches. `spk repo list`
shows what is active. Configuration is `/etc/spk-repo-conf.yaml`.

## Trust

Repository metadata is verified against `repomd.xml.asc`, downloads against the
checksums in the metadata, and packages by rpm against the repository key.
Unsigned or wrongly signed packages are refused.

## Building and testing

Needs libsolv (`libsolv-devel`) and Rust 1.89 or newer.

```
cargo build --release
cargo test --release
tests/e2e.sh target/release/spk    # needs rpm-build, createrepo_c, gnupg2, rpm-sign, sudo
```

## Contributing

Sign off your commits (`git commit -s`); see DCO.md. MIT licensed.
