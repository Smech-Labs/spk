# Contributing to spk

## Developer Certificate of Origin

Every commit must carry a `Signed-off-by:` trailer certifying the
contribution under the [DCO](DCO.md), the same mechanism used by the
Linux kernel, Docker, and most CNCF projects. This is checked
automatically on every pull request (`.github/workflows/dco.yml`) and
PRs with unsigned commits will fail CI.

Sign off by committing with `-s`:

```
git commit -s -m "..."
```

This appends a trailer matching your commit author identity:

```
Signed-off-by: Your Name <your@email>
```

To fix commits that are missing it:

```
git commit --amend -s          # the most recent commit
git rebase --signoff <base>     # a whole range of commits
```

## AI-assisted contributions

AI-assisted work is welcome under the same terms as any other contribution.
Disclose the tool with an `Assisted-by: <tool and model>` trailer. Older commits
used `Co-Authored-By:` for this; that trailer is now only for people.

Only a person signs off. You certify the DCO however the first draft was
produced, so read and understand the code before you sign.

## License

spk is MIT-licensed (see [LICENSE](LICENSE)). By contributing, you
agree your contribution is provided under the same license.
