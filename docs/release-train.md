# Vita and Venus release train

Both projects use the Bangkok calendar. The first four-week window starts Monday, 7 December 2026. The first stable review is due Monday, 4 January 2027, after 28 days. If stable approval arrives late, the next freeze moves to the following Monday. Each repository owns its releases, version numbers and write token.

| Channel | Source | Publication |
| --- | --- | --- |
| Nightly | `master` | At 01:31, publish a dated prerelease if the commit changed. |
| Beta | `beta` | Cut from master at the start of the window. Publish the first candidate and at most one changed candidate per Bangkok calendar week. CI checks daily at 02:51 to recover from missed runs. |
| Stable | Tested pair | At the end of week four, wait for a single approval on Vita. Each repository publishes its approved binary and advances its own `stable` branch. |

### Working on a release

Continue feature work on `master`. Apply release fixes to `beta` and carry them back to `master` before the next cut. Opening an issue with the `release-blocker` label in either repository holds Stable. Close it or remove the label after resolving the problem. A delayed train keeps its beta branches until both promotions complete. Venus pins the shared train script from Vita in its channel workflow. Update that revision when changing release policy. Files already published under a versioned tag retain their original contents.

An unchanged project stays on its last stable version. For a changed project the cut picks the next patch, or the higher version declared on master. To plan a minor or major release, set the desired version on master before the cut. The beta tag identifies the weekly candidate, for example `v0.0.3-beta.2`. Its executable reports the proposed stable version so the approved bytes can ship unchanged. Nightly tags include the build date and source SHA. Use the full prerelease tag in `VITA_RELEASE` or `VENUS_RELEASE` to install it. GitHub's `latest` stays on Stable.

### Reviewing the pair

The **Verify and approve the stable pair** workflow in Vita downloads the released binaries by tag and verifies their SHA-256 digests. Vita releases with a self-hosted formatter ship `vitafmt` and its checksum alongside `vitac`; the optional formatter digest is included in the approval receipt, exercised in stable verification, and promoted with the same bytes. Older releases that lack both formatter assets are still supported. It runs a new project, builds it in release mode, rebuilds Venus from its matching source and records native benchmark measurements. A Wednesday preview starts in week three. The end-of-cycle run lists the exact versions, commits and digests in its job summary. Review the compatibility results and benchmark report in GitHub Actions, then approve the `stable` environment deployment. If the candidate changed while awaiting approval, CI requires a new verification. Choose **Run workflow** with **verify_current** to exercise the existing stable pair at any time.

Vita records the decision as an annotated `train/approved/YYYY-MM-DD` tag. Both repositories use their own GitHub tokens to promote exactly those digests; Venus checks at least every six hours. The next cut waits for both stable branches. A cycle in which neither project changed closes without publishing or requesting approval. To retry a failed or delayed job, run **Release channels** on master with the appropriate channel. Set the `stable` environment's required reviewer in Vita's repository settings. The approval job checks that the rule is present before recording a changed pair.
