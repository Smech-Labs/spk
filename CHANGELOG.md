# Changelog

## 2.7.0

spk now manages RPM packages. This is a breaking change: the `.spkg` format,
the Ed25519-signed index and the old config format are gone. RC4 systems stay
on the 2.6 line (security fixes only).

- Packages and repositories are standard RPM: `repomd.xml`, `primary.xml`,
  `filelists.xml`. Dependency solving is libsolv in its RPM mode (rich
  dependencies, obsoletes, weak dependencies), so spk and `rpm` agree.
- Installation and removal run through `rpm` in one transaction, so
  scriptlets, triggers and file handling are rpm's. `SPK_ROOT` installs into
  another root.
- Trust: repository metadata is checked against `repomd.xml.asc` with the
  repository key, every download against the checksum in the metadata, and
  every package signature by rpm itself. Unsigned packages are refused.
- Channels: `rolling` (default) and `rolling-testing`, each a separate
  repository, each with a `-nonfree` repository next to it. Four repositories
  exist by default; only those of the followed channel are active.
  `spk channel [name]`, `spk repo list|enable|disable`.
- Commands: install, remove, upgrade, search, info, list, update, clean.
  Options -y, -n/--dry-run, -C/--cached.
- Parallel, resumable package downloads with a cache.
- Protected packages (spk, rpm, glibc, bash, systemd, coreutils, filesystem,
  smechos-release) cannot be removed.
- New: `tests/e2e.sh`, an end-to-end test against a signed local repository.
- Not yet: the Discover backend (2.7.1), offline updates, rollback.


## 2.6.2

- Add an optional `directory` to repository entries. Indexes, signatures,
  and downloads use the selected subdirectory. Existing flat repos are unchanged.

## 2.6.1

- Report an unreachable repository as an error that names the cause (for
  example a missing CA bundle, curl error 77) instead of silently skipping it
  and answering `Unknown packages` for packages the repository publishes.
- Create the private transaction staging directory in-process instead of
  running `mktemp`, which the base image may not ship. This fixes
  `No such file or directory (os error 2)` after the downloads finished.

## 2.6.0

- Plan multi-package install, remove, and system upgrades together. Ask for
  confirmation unless `--yes` is supplied; accept Enter as No.
- Cache parallel, resumable downloads and verify all archive checksums before
  installing. Report progress without terminal control codes when redirected.
- Use libsolv exclusively for dependency resolution.
- Retire package build, image build, and deploy commands. Move project
  information into `spk version`.
- Use the name Smech Package Keeper consistently.
