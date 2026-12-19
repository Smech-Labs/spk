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

| Channel           | Repository        |
| ----------------- | ----------------- |
| `rolling`         | `rolling`         |
| `rolling-testing` | `rolling-testing` |

`spk channel` shows it, `spk channel rolling-testing` switches (it enables one repository and disables the
other). `spk repo list` shows what is active.

## Repository configuration

Repositories are standard `.repo` files, the format dnf and yum read: every `*.repo` in `/etc/yum.repos.d/`
(override the directory with `SPK_REPO_DIR`). Any repository works, ours or a vendor's. Supported keys: `name`,
`baseurl`, `enabled`, `priority`, `gpgkey`, `gpgcheck` (default on), `repo_gpgcheck`; `$basearch` and
`$releasever` are expanded. `metalink` and `mirrorlist` are not supported yet. SmechOS ships `smechos.repo`;
without any `.repo` file spk uses the same two definitions built in.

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
