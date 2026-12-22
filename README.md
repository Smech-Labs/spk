# spk

## Protest notice

Anthropic now restricts help with LLM pretraining research in its newest
models. Claude Opus 5.6 detects that work and hands it to an older model,
with a notice to the user. Opus 5.6 and Sonnet 5.6 are also trained to know
less about pretraining, model architectures and kernels. Anthropic says
fine-tuning and other machine learning work are not targeted, and gives
safety as its reason.

I object to this. Who gets to build models should not be decided by one
company that keeps those capabilities for its own research.

SPK stays under the MIT license. I considered MIT + No Claude (MITNC-1.0),
but it is not an open source license, and it would keep SPK out of Fedora,
Debian and other distributions.

Anthropic's own words:

- [Expanding our safeguards on AI research](https://www.anthropic.com/news/expanding-safeguards-ai-research)
- [Introducing Claude Opus 5.6 and Claude Sonnet 5.6](https://www.anthropic.com/claude-opus-5-6-and-sonnet-5-6)

— Smech, December 2026

## About spk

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

## Repositories

spk is not tied to any distribution or repository layout. Repositories are standard `.repo` files, the format dnf
and yum read: every `*.repo` in `/etc/yum.repos.d/` (override the directory with `SPK_REPO_DIR`). There are no
built-in repositories and no channels: what the files describe is what spk uses. `spk repo list` shows them,
`spk repo enable|disable <id>` edits `enabled=` in the file that defines one, and `--enablerepo=<id>` and
`--disablerepo=<id>` (`*` for all) change it for a single run. Supported keys: `name`,
`baseurl`, `enabled`, `priority`, `gpgkey`, `gpgcheck` (default on), `repo_gpgcheck`; `$basearch` and
`$releasever` are expanded. `metalink` and `mirrorlist` are not supported yet. SmechOS ships its repositories as `smechos.repo`, like any other distribution would.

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
