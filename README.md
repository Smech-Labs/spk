# spk

spk is a package manager for RPM systems, meant as a replacement for DNF on any distribution (not every DNF
feature is there yet). libsolv solves dependencies, `rpm` installs and removes packages.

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

## Repositories

spk is not tied to any distribution or repository layout. Repositories are standard `.repo` files, the format dnf
and yum read: every `*.repo` in `/etc/yum.repos.d/` (override the directory with `SPK_REPO_DIR`). There are no
built-in repositories and no channels: what the files describe is what spk uses. `spk repo list` shows them,
`spk repo enable|disable <id>` edits `enabled=` in the file that defines one, and `--enablerepo=<id>` and
`--disablerepo=<id>` (`*` for all) change it for a single run. Supported keys: `name`,
`baseurl`, `enabled`, `priority`, `gpgkey`, `gpgcheck` (default on), `repo_gpgcheck`; `$basearch` and
`$releasever` are expanded. Variables are found as DNF finds them (`--releasever`, `/etc/dnf/vars`, the
`system-release(releasever)` provide). `metalink` and `mirrorlist` are followed when there is no `baseurl`; package
downloads stay on the mirror that delivered the metadata.

## Kernels

Install-only packages are installed next to the versions already there. As with DNF, `installonlypkgs` and
`installonly_limit` (default 3) are read from `/etc/dnf/dnf.conf`, and the running kernel is never removed.

## Protected packages

spk refuses to remove `spk`, `rpm`, `glibc`, `bash`, `systemd`, `coreutils`, `filesystem`, the package providing
`system-release`, and the names listed in `/etc/spk/protected.d/*.conf` or `/etc/dnf/protected.d/*.conf`.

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
