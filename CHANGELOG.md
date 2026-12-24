# Changelog

## 2.7.1

spk now has a front end in Plasma Discover and behaves like a full replacement for DNF on a current Fedora.
Release test: Discover picks spk as its backend, installs Firefox, and Firefox launches.

### Changes you may need to act on

- The confirmation is now `Proceed? [Y/N/S]`. `y` installs, `s` simulates, and anything else, including Enter, cancels.
- In `--json` output the key `evr` is now `rpmevr`, in packages and in plan steps. RPM's Epoch:Version-Release is
  written RPMEVR, because EVR means Evert in SmechOS. Front ends that read `evr` must be updated.

### Installing and removing

- A progress bar for downloading (bytes and speed), installing and removing, shown on terminals.
- Every action is reported as it happens: phases, packages, scriptlets, triggers and key imports. Shell scriptlets
  also print the commands they run.
- Simulate lists what would be installed and removed with the scriptlets each package brings, has `rpm` test the
  transaction, changes nothing and asks again. It downloads the packages to do this.
- Install-only packages (kernels, including `smech-linux`) are added next to the old ones. `installonly_limit`
  (default 3) is kept and the running kernel is never removed.

### New commands and options

- `spk distro-sync [pkg...]` makes packages match the repositories exactly, downgrading where they offer an older
  version. `spk downgrade <pkg>...` moves to the next older version.
- `spk install name-version` and `name-version-release` select a version.
- `list updates`.
- `--only-repo=<id>` solves against one repository alone.
- `--allowerasing` lets the solver remove installed packages to resolve a conflict. Protected packages are still
  refused.
- `--json` output for front ends: queries print arrays, transactions print JSON lines.

### Repositories

- Repository files are read from all the directories DNF uses, including `/usr/share/dnf5/repos.d`, and their override
  directories. `spk repo enable|disable` writes an override for a packaged file instead of editing it.
- `metalink` and `mirrorlist` repositories, and several `baseurl` entries, with fallback between mirrors.
- `$releasever` is found as DNF finds it (`--releasever`, `/etc/dnf/vars`, `system-release(releasever)`), also in
  `gpgkey`.
- `spk update` installs the repository's AppStream catalog, so software centers can list applications.
- Evert: a repository can publish a list of withdrawn builds. spk hides them, replaces installed ones with the best
  remaining build, and runs `upgrade` as a distro-sync while the list is published.
- With `--only-repo`, spk warns when another enabled repository still offers a higher-epoch build.

### Fixes

- spk saw no repositories on a current Fedora Rawhide.
- A metalink server lagging behind the mirrors made every update fail. Cached, already verified metadata is now kept
  when a mirror serves exactly it and the metalink only knows older files.
- A checksum that could not be computed was reported as a mirror mismatch.
- Version comparison: numbers are compared without their leading zeros.
- A freshly built root with an empty `/var/lib/rpm` is read correctly, and a database that cannot be read is an error
  instead of an empty system.
- No distribution-specific names are left in spk: protected packages come from a small built-in list, the
  `system-release` provider and the `protected.d` files of spk and DNF.

### Performance

- Listing, search and info no longer load the file lists. On Fedora Rawhide, `list all` went from 13.3 s and 441 MiB
  to 5.9 s and 195 MiB.

### Plasma Discover

The backend is separate: [smechos-discover-spk](https://github.com/Smech-Labs/smechos-discover-spk).

## 2.7.0.2

spk is universal: no channels, no built-in repositories.

- The `spk channel` command is gone, and so are the built-in `rolling` and `rolling-testing` definitions. spk uses
  whatever the `.repo` files describe, so any repository layout works, SmechOS's or not. SmechOS ships `smechos.repo`
  like any distribution ships its repository files; moving between its repositories is `spk repo enable|disable`.
- New options like dnf's: `--enablerepo=<id>` and `--disablerepo=<id>` (`*` for all, comma-separated) change the
  enabled repositories for one run.
- With no `.repo` files spk says that no repository is enabled instead of assuming SmechOS.
- Cargo wants three-part versions, so 2.7.0.2 is `2.7.0+2` in Cargo.toml and is shown as 2.7.0.2.

## 2.7.0.1

Repository configuration is now universal.

- Repositories are standard `.repo` files (every `*.repo` in `/etc/yum.repos.d/`, `SPK_REPO_DIR` overrides), the
  format dnf and yum use, so any vendor repository works as it is. The spk-specific `/etc/spk-repo-conf.yaml`
  and `SPK_REPO_CONF` are gone, and so is the YAML dependency.
- The channel is which of `rolling` and `rolling-testing` is enabled; `spk channel` and `spk repo enable|disable`
  edit `enabled=` in the file that defines the repository and leave the rest of the file alone.
- Without any `.repo` file the two SmechOS repositories are built in.
- `$releasever` is expanded (VERSION_ID of the system, or `rolling`). Repositories that only have a `metalink` or
  `mirrorlist` are refused with a clear message.
- Cargo wants three-part versions, so 2.7.0.1 is `2.7.0+1` in Cargo.toml and is shown as 2.7.0.1.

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
  repository. Two repositories exist by default (there are no nonfree repositories); only those of the followed channel are active.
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
