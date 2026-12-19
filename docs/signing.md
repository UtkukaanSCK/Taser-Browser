# Code signing for Windows (#32)

Written 2026-12-14 on master `a23d7ea`, from the public pages cited under
[Sources](#sources) (read that day) and from Taser's own repository. The
release facts were brought up to date on 2026-12-19, after 0.5.0, from the
GitHub API. Nothing was applied for and no account was made. The
question: how can `taser.exe` and the two Setups be code-signed for free,
or nearly free, so that SmartScreen stops warning on a fresh download, and
what does Taser lack for it?

Short answers:
- **SignPath Foundation is the only free option, and the only one that
  signs from CI.** The certificate is issued to SignPath Foundation, not
  to Taser or its owner. Each release waits for a person's approval in
  SignPath. [terms] [docs-gh]
- **Azure Artifact Signing (formerly Trusted Signing) is closed to
  Taser's owner.** Public-trust certificates go to individuals in the
  United States or Canada only, and Türkiye is not on the list for
  organisations either. It would cost $9.99 a month. [az-quick] [az-price]
- **Certum's Open Source Code Signing is open to an individual, for €49
  (cloud) or €69 (card and reader).** The certificate names the owner:
  "Open Source Developer, <name>". Certum's pages describe interactive
  signing only (a phone app gives the access code), so a release would be
  signed on the owner's PC, not in CI. [certum-cloud] [certum-docs]
- **Recommendation: apply to SignPath Foundation, with Certum as the
  fallback if it says no.** Taser's licence, public repository, tag-built
  releases on GitHub-hosted runners and existing releases fit SignPath's
  terms. The doubtful points are its reputation (33 Setup downloads
  over four releases by 2026-12-19) and whether SignPath's origin check
  accepts a tag rather than a branch. Each is below.
- **The release workflow needs two signing rounds per release.** Setup
  embeds `taser.exe` compressed (`taser.z`), so no signing service can
  reach inside it. `taser.exe` is signed first, then Setup is built
  around the signed exe, then Setup is signed. A sketch is under
  ["What release.yml would become"](#what-releaseyml-would-become). It is
  not wired in.

Nothing here changes Taser or its release workflow.

## What is signed

Per architecture (x64 on `windows-latest`, ARM64 on `windows-11-arm`):
- `taser.exe`, the browser. It is compressed into Setup as `taser.z`
  (`installer/src/install.rs`, `PAYLOAD`).
- `taser-setup.exe` or `taser-setup-arm64.exe`. Installed, Setup copies
  itself as `uninstall.exe` (`installer/src/main.rs`), so signing Setup
  signs the uninstaller too.

Both exes already carry a version resource with `ProductName` "Taser" and
`ProductVersion` from `Cargo.toml` (`build/res.rs`), which SignPath's
metadata rule asks for. [terms]

## SignPath Foundation

SignPath Foundation gives open source projects a free SignPath.io
subscription and signs with "a code signing certificate ... issued to
SignPath Foundation". The Foundation is then named as "the publisher of
the OSS project". [terms] Its terms page is headed "Code of conduct" and
marked as a draft. [terms]

### Its requirements, and Taser against them

| Requirement | Source | Taser today | Missing |
| --- | --- | --- | --- |
| An OSI-approved licence "without commercial dual-licensing for all components" | [terms] | MIT (`LICENSE`; GitHub detects MIT). No dual licensing. | nothing |
| No proprietary components; system libraries may be included | [terms] | `taser.exe` statically links Microsoft's `WebView2LoaderStatic.lib` from the WebView2 SDK, a binary under a BSD-style licence (`THIRD-PARTY-NOTICES.txt`). The WebView2 Runtime is Windows' own and not shipped. uBlock Origin Lite is downloaded at run time, not shipped. | Say so in the application: the loader is the one component that is not built from source here. |
| "Actively maintained" | [terms] | 196 commits on `master` by 2026-12-19 (`a2ae15c`), since the repository was made on 2026-11-12; four releases. | nothing |
| "Already released in the form that should be signed" | [terms] | v0.3.0, v0.3.1 and v0.4.0 are released with `taser-setup.exe`; v0.5.0 (2026-12-18) with `taser-setup.exe` and `taser-setup-arm64.exe`. | nothing |
| Functionality described on the download page | [terms] | README and the release notes. | nothing |
| "A certain verifiable reputation" for executables | [terms] | Public repository, 5 stars, 1 fork; 33 Setup downloads over four releases, 2 of them of the ARM64 Setup (2026-12-19). | Nothing can be prepared for this; it is the most likely reason for a refusal. |
| MFA for "all team members" on SignPath and on GitHub | [terms] | Not known: the GitHub API did not return the account's 2FA state to this session. | Both code owners (`.github/CODEOWNERS`: @UtkukaanSCK, @JosephDoUrden) turn on 2FA, and MFA on SignPath once accounts exist. |
| Roles: authors, reviewers (every outside change reviewed), approvers (each signing request) | [terms] | `protect-master.json` requires a pull request with one code-owner approval; `protect-release-tags.json` guards tags. | Name the approver(s) in SignPath and in the code signing policy. |
| A "Code signing policy" on the home page, with "Free code signing provided by SignPath.io, certificate by SignPath Foundation", the team roles and members | [terms] | None. | The README section drafted below, added only once SignPath accepts. |
| A privacy policy link, or the standard sentence that the program sends nothing unless asked | [terms] | `docs/privacy-and-security.md` "Privacy" describes the daily update check, the update download and the Chrome Web Store requests. The standard sentence would not be true: the daily check and the first-run uBlock Origin Lite install (unless Setup's box is cleared) happen without a later question. | Link the privacy section, not the sentence. Setup's privacy page links it. |
| Software that sends user data must describe it, show the policy during installation, and let users turn it off | [terms] | Taser sends no user data. Its own requests go to fixed hosts with no cookie or profile data. The update check has a switch. The first-run uBlock Origin Lite install is a box on Setup's privacy page, ticked by default (`first_run_ublock`, `docs/extensions.md`), and that page links the privacy section. | None left in the code. A profile Setup never wrote still installs it, as before. |
| Uninstallation offered | [terms] | Settings > Apps, or `uninstall.exe` (`docs/install.md`). | nothing |
| No change to system configuration without warning | [terms] | Setup asks before shortcuts and other choices. | nothing |
| "Built from source code in a verifiable way"; build scripts and CI count as source | [terms] | `release.yml` builds from a `v*` tag on GitHub-hosted runners, with provenance attestations for each Setup and `taser.exe`. | Signing steps (below). |
| For open source projects, "all jobs" ran on GitHub-hosted runners | [docs-gh] | `windows-latest`, `windows-11-arm` and `ubuntu-latest`: all GitHub-hosted. | nothing |
| Each release approved by hand | [terms] [docs-projects] | none | An approver approves each request in SignPath (two per release, see below). |

### How SignPath signs from GitHub Actions

- The build uploads the unsigned files with `actions/upload-artifact` (v4
  or later), then `signpath/github-action-submit-signing-request` (`@v3`
  in the docs) sends that artifact's id. SignPath fetches the artifact
  from GitHub, checks where it came from, waits for approval, signs, and
  the action downloads the signed files. [docs-gh] [action]
- Inputs it needs: `api-token`, `organization-id`, `project-slug`,
  `signing-policy-slug`, `github-artifact-id`, and optionally
  `artifact-configuration-slug`, `wait-for-completion` (default true),
  `wait-for-completion-timeout-in-seconds` (default 600) and
  `output-artifact-directory`. [action]
- Origin verification checks the repository URL, the branch (from the
  signing policy), the commit and the build's job URL, and that the
  artifact was a workflow artifact before signing. A policy can limit the
  allowed branch names. The pages do not mention tags. [docs-origin]
  [docs-projects]
- Build policies can forbid signing a re-run (`disallow_reruns`) and
  require GitHub-hosted runners (`runners.require_github_hosted`). SCM
  policies can require repository rules such as `non_fast_forward` and
  `pull_request`. [docs-policies]
- An artifact configuration (XML) says which files in the artifact to
  sign. A zip artifact needs a `<zip-file>` root. `<pe-file>` signs an
  `.exe` with `<authenticode-sign/>`. Deep signing exists for MSI, CAB,
  APPX, MSIX, NuGet, JAR and ZIP, not for an exe inside an exe.
  [docs-syntax] [docs-ref]
- A signing policy marked for release signing can require approval; the
  approvers get an email for each request. [docs-projects]

## The alternatives

### Azure Artifact Signing (formerly Trusted Signing)

- Microsoft's managed signing service, "currently in public preview" on
  its documentation index. [az-docs]
- **Price:** Basic $9.99 a month (5,000 signatures), Premium $99.99 a month
  (100,000), $0.005 per signature over the quota (Azure's retail price
  list; Microsoft's pricing page fills its figures in by script).
  [az-price] [az-api] It needs a paid Azure subscription, and billing
  starts when the account is made. [az-faq]
- **Eligibility:** "Public Trust certificates are available to
  organizations in the United States, Canada, the European Union, the
  United Kingdom, Australia, New Zealand, Japan, South Korea, Singapore,
  Switzerland, Norway, and Israel. Individual developers must be located in
  the United States or Canada." [az-quick] **An individual in Türkiye
  cannot get a public-trust certificate.** Private Trust has no such
  limit, but Windows does not trust it on users' PCs.
- The certificate names the validated legal name; certificates live three
  days, so every signature is timestamped. [az-quick] [az-integrations]
- It has a GitHub Action (`azure/artifact-signing-action`), so it would sign
  in CI. [az-integrations]

### Certum Open Source Code Signing

- For individuals only, for software "under the Open Source licence". The
  project "must be publicly available and indicate clearly the
  subscriber's relationship with the project". A certificate found to
  sign commercial software is revoked. No country limit was found.
  [certum-docs] [certum-shop]
- **Price:** €49 in the cloud (SimplySign), €69 with a card and reader,
  €25 for the certificate alone for card holders. [certum-cloud]
  [certum-set] [certum-shop] The validity period is not stated on the
  pages read.
- **Identity:** ID card, passport or driving licence, a utility bill in
  the subscriber's name, and the project's address. Automatic online
  verification is offered. [certum-docs]
- **Name:** the owner's own name, with "Open Source Developer" in the
  common name and as the organisation. [certum-set] [certum-docs]
- **Signing:** with SimplySign, a phone app gives the access code for each
  session; with the card, the card sits in a reader on the owner's PC.
  Neither page mentions CI or unattended signing. [certum-cloud]
  [certum-set] Signing would leave CI: the owner downloads the release's
  `taser.exe`, signs it, and the Setup build would have to wait for it.
- It is not EV. Certum says only that it helps build SmartScreen
  reputation, and that its users "will be less likely to see" the
  warning. [certum-set]

### Side by side

| | SignPath Foundation | Azure Artifact Signing | Certum Open Source |
| --- | --- | --- | --- |
| Cost | free | $9.99 a month and up | €49 or €69 |
| Open to an individual in Türkiye | yes (no country rule found) | no | yes (no country rule found) |
| Name on the certificate | SignPath Foundation | the validated legal name | "Open Source Developer, <owner's name>" |
| Signs in CI | yes, from the GitHub artifact | yes | no (interactive) |
| Who must act per release | an approver in SignPath | nobody | the owner, at their PC |
| Conditions on the project | many (table above), at their discretion | none beyond identity | open source, public project |
| SmartScreen | not stated | reputation "builds up automatically" by file hash | "less likely" to warn |

None of them promises that SmartScreen will not warn on a fresh download.
Microsoft says reputation builds up by download history. [az-faq]

## Recommendation

1. **Apply to SignPath Foundation.** It is free, keeps signing inside the
   release workflow (where the provenance attestations already are), and
   asks for a person's approval of each release, which
   `docs/v0.4-design.md` (c) counts as protection against a stolen
   workflow.
2. **Before applying:** turn on 2FA for both code owners. (Both Setups
   have been released since 0.5.0, so both can be asked for. The two
   privacy points are done: Setup links the privacy section and asks
   before the first-run uBlock Origin Lite install.)
3. **If SignPath says no** (most likely for reputation), buy Certum's
   cloud certificate and sign on the owner's PC. The release workflow
   would then stop after `taser.exe` and wait for an upload; that design
   is not drawn here.
4. Azure is out unless the owner forms an organisation in a listed
   country.

What it gives the in-app updater: a later Authenticode check
(`docs/v0.4-design.md`, "(c) Authenticode, once #32 lands") would match
every project the Foundation signs, so `SHA256SUMS.txt` and the
attestations stay the checks.

## What release.yml would become

A sketch, not wired in. The jobs that run cargo hold no secret and no
token that can write, as today. The SignPath token is a repository
secret used only by the two signing jobs, which check out nothing and
run no repository code. A pull request or manual run (the dry run) skips
both signing jobs and builds Setup around the unsigned `taser.exe`, as
now.

```yaml
jobs:
  build:              # x64 and arm64, as today, up to taser.exe
    # cargo test; cargo build --release (taser.exe only); the PE machine check
    # upload-artifact: unsigned-taser-${{ matrix.arch }} (taser.exe)

  sign-taser:         # tag pushes only; one request for both exes, one approval
    needs: build
    if: github.event_name == 'push' && github.ref_type == 'tag'
    runs-on: ubuntu-latest
    permissions:
      actions: read   # SignPath fetches the artifact with this job's token
    steps:
      - uses: actions/download-artifact@<pinned>   # both unsigned-taser-* into x64/ and arm64/
      - id: unsigned
        uses: actions/upload-artifact@<pinned>     # one artifact: x64/taser.exe, arm64/taser.exe
        with: { name: taser-unsigned, path: taser/ }
      - uses: signpath/github-action-submit-signing-request@<pinned v3>
        with:
          api-token: ${{ secrets.SIGNPATH_API_TOKEN }}
          organization-id: <from SignPath>
          project-slug: taser
          signing-policy-slug: release-signing
          artifact-configuration-slug: taser
          github-artifact-id: ${{ steps.unsigned.outputs.artifact-id }}
          wait-for-completion: true
          wait-for-completion-timeout-in-seconds: 21600   # the approval is by hand
          output-artifact-directory: signed/
      - uses: actions/upload-artifact@<pinned>     # signed-taser (x64/, arm64/)

  setup:              # x64 and arm64; runs cargo, so no secret
    needs: [build, sign-taser]
    if: always() && needs.build.result == 'success' && needs.sign-taser.result != 'failure'
    # checkout; toolchain; download signed-taser (tag) or unsigned-taser-* (dry run)
    # on a tag: Get-AuthenticodeSignature taser.exe is Valid and its signer is
    #   SignPath Foundation; the PE machine check again
    # TASER_EXE=<that exe> cargo build --release --locked -p taser-setup
    # the Setup size check; upload-artifact: unsigned-setup-${{ matrix.arch }}

  sign-setup:         # tag pushes only; one request for both Setups, one approval
    # as sign-taser, with artifact-configuration-slug: setup

  verify:             # as today, over the signed Setups (or unsigned in a dry run):
    # SHA256SUMS.txt is written after signing, so the in-app update checks
    # the files people download

  release:            # as today; the attestations name the signed files
```

Two approvals per release, minutes apart: one for both `taser.exe`, one
for both Setups. The Setup build waits on the first.

## Drafts

### Artifact configurations (entered in SignPath, not in the repository)

SignPath keeps artifact configurations in its project; the docs say only
to keep the slug in the repository. [docs-syntax] These are the two it
would hold.

`taser` (the artifact `taser-unsigned`):

```xml
<?xml version="1.0" encoding="utf-8"?>
<artifact-configuration xmlns="http://signpath.io/artifact-configuration/v1">
  <zip-file>
    <pe-file path="x64/taser.exe">
      <authenticode-sign/>
    </pe-file>
    <pe-file path="arm64/taser.exe">
      <authenticode-sign/>
    </pe-file>
  </zip-file>
</artifact-configuration>
```

`setup` (the artifact `setup-unsigned`):

```xml
<?xml version="1.0" encoding="utf-8"?>
<artifact-configuration xmlns="http://signpath.io/artifact-configuration/v1">
  <zip-file>
    <pe-file path="taser-setup.exe">
      <authenticode-sign/>
    </pe-file>
    <pe-file path="taser-setup-arm64.exe">
      <authenticode-sign/>
    </pe-file>
  </zip-file>
</artifact-configuration>
```

### Pipeline policy

The docs show this format and say a policy may be "stored in a source code
repository", but name no path, so it stays here. [docs-policies]

```yaml
github-build-policies:
  version: '1.0'
  disallow_reruns: true          # a failed release gets a new tag, not a re-run
  runners:
    require_github_hosted: true

github-scm-policies:
  version: '1.0'
  ruleset_constraints:
  - enforced_from: CURRENT_BUILD
    rules:
      - type: non_fast_forward
      - type: pull_request
        parameters:
          required_approving_review_count: 1
```

### The README's code signing policy (only once SignPath accepts)

```markdown
## Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io),
certificate by [SignPath Foundation](https://signpath.org).

- Committers and reviewers: [@UtkukaanSCK](https://github.com/UtkukaanSCK),
  [@JosephDoUrden](https://github.com/JosephDoUrden)
- Approvers: [@UtkukaanSCK](https://github.com/UtkukaanSCK)

Each release is built by `.github/workflows/release.yml` on GitHub-hosted
runners from a `v*` tag, and every signing request is approved by hand.

Privacy: what Taser sends on its own (the daily update check, updates and
Chrome Web Store requests) is in
[docs/privacy-and-security.md](docs/privacy-and-security.md#privacy).
```

The "Install" sections of the README and `docs/install.md` would then drop
"Not signed".

### Application text

SignPath's form is embedded from HubSpot and its questions did not load
from the page, so these answers are by topic, to paste where they fit.
[apply]

- **Project:** Taser, a light web browser for Windows built on the system's
  WebView2, written in Rust.
- **Repository:** https://github.com/UtkukaanSCK/Taser-Browser (public).
- **Home and download page:** the repository's README and its Releases
  page.
- **Licence:** MIT, for the whole project; no dual licensing.
- **What to sign:** `taser.exe` (the browser) and its installers
  `taser-setup.exe` (x64) and `taser-setup-arm64.exe` (ARM64). The
  installer embeds `taser.exe` and installs a copy of itself as the
  uninstaller.
- **Build:** GitHub Actions, `.github/workflows/release.yml`, on
  GitHub-hosted runners (`windows-latest`, `windows-11-arm`,
  `ubuntu-latest`), from a `v*` tag, with the Rust toolchain pinned in
  `rust-toolchain.toml` and `Cargo.lock`. Each release already carries
  GitHub build provenance attestations. Releases are drafts until a
  maintainer publishes them.
- **Third-party binaries:** `taser.exe` statically links Microsoft's
  `WebView2LoaderStatic.lib` from the WebView2 SDK (BSD-style licence).
  The WebView2 Runtime is part of Windows and is not shipped. Everything
  else is built from source (Rust crates, listed in
  `THIRD-PARTY-NOTICES.txt`).
- **Network and privacy:** Taser checks GitHub for a new release once a
  day (a switch in its settings turns this off) and installs uBlock
  Origin Lite from the Chrome Web Store on the first start, if the user
  leaves that box on Setup's privacy page ticked. It sends no
  cookies, credentials or profile data: `docs/privacy-and-security.md`,
  "Privacy".
- **Team:** Utku Kaan Saçak (@UtkukaanSCK), author and approver;
  @JosephDoUrden, maintainer and reviewer. Changes to `master` need a pull
  request approved by a code owner. Both accounts use 2FA.
- **Releases so far:** 0.3.0 (2026-12-03), 0.3.1 (2026-12-05), 0.4.0
  (2026-12-12) and 0.5.0 (2026-12-18), the first with an ARM64 Setup.

The 2FA sentence is true only once both owners have turned it on.

## Not verified

- Whether SignPath's origin verification accepts a build from a tag
  (`refs/tags/v*`). Its pages speak of branches only. [docs-origin]
  [docs-projects]
- The application form's questions, and how long a decision takes. [apply]
- Whether the Foundation counts `WebView2LoaderStatic.lib` as a system
  library, and whether a box ticked by default in Setup is enough consent
  for the first-run uBlock Origin Lite install.
- The longest `wait-for-completion-timeout-in-seconds` the action allows. A
  GitHub-hosted job stops after six hours anyway.
- Whether a SignPath Foundation or Certum signature removes SmartScreen's
  warning for a new Taser release. Neither promises it.
- Certum's validity period and renewal price, and whether SimplySign can
  sign without a person at the phone.
- Azure's prices come from its retail price list (effective 2024-06-01),
  not from the pricing page, which showed no figures.

## Sources

Read 2026-12-14.

- terms: [SignPath Foundation, "Code of conduct" (draft)](https://signpath.org/terms)
- about: [SignPath Foundation, About](https://signpath.org/about)
- apply: [SignPath Foundation, Apply](https://signpath.org/apply) (form embedded from HubSpot; source https://github.com/SignPath/fdn-website/blob/main/docs/apply.md)
- docs-gh: [SignPath docs, GitHub trusted build system](https://docs.signpath.io/trusted-build-systems/github)
- action: [SignPath, `github-action-submit-signing-request`](https://github.com/SignPath/github-action-submit-signing-request) (`action.yml`)
- docs-origin: [SignPath docs, Origin verification](https://docs.signpath.io/origin-verification)
- docs-projects: [SignPath docs, Projects (signing policies, approvals)](https://docs.signpath.io/projects)
- docs-policies: [SignPath docs, Pipeline policies](https://docs.signpath.io/pipeline-policies)
- docs-syntax: [SignPath docs, Artifact configuration syntax](https://docs.signpath.io/artifact-configuration/syntax)
- docs-ref: [SignPath docs, Artifact configuration reference](https://docs.signpath.io/artifact-configuration/reference)
- az-docs: [Microsoft Learn, Artifact Signing](https://learn.microsoft.com/en-us/azure/artifact-signing/)
- az-quick: [Microsoft Learn, Artifact Signing quickstart (prerequisites, identity validation)](https://learn.microsoft.com/en-us/azure/artifact-signing/quickstart)
- az-faq: [Microsoft Learn, Artifact Signing FAQ](https://learn.microsoft.com/en-us/azure/artifact-signing/faq)
- az-integrations: [Microsoft Learn, Artifact Signing integrations](https://learn.microsoft.com/en-us/azure/artifact-signing/how-to-signing-integrations)
- az-price: [Azure, Artifact Signing pricing](https://azure.microsoft.com/en-us/pricing/details/trusted-signing/)
- az-api: [Azure retail prices API](https://prices.azure.com/api/retail/prices?$filter=serviceName%20eq%20%27Trusted%20Signing%27)
- certum-shop: [Certum, Code Signing](https://shop.certum.eu/code-signing.html)
- certum-set: [Certum, Open Source Code Signing (set)](https://shop.certum.eu/open-source-code-signing.html)
- certum-cloud: [Certum, Open Source Code Signing in the Cloud](https://shop.certum.eu/open-source-code-signing-on-simplysign.html)
- certum-docs: [Certum, Code signing: required documents](https://support.certum.eu/en/code-signing-required-documents/)

[terms]: https://signpath.org/terms
[about]: https://signpath.org/about
[apply]: https://signpath.org/apply
[docs-gh]: https://docs.signpath.io/trusted-build-systems/github
[action]: https://github.com/SignPath/github-action-submit-signing-request
[docs-origin]: https://docs.signpath.io/origin-verification
[docs-projects]: https://docs.signpath.io/projects
[docs-policies]: https://docs.signpath.io/pipeline-policies
[docs-syntax]: https://docs.signpath.io/artifact-configuration/syntax
[docs-ref]: https://docs.signpath.io/artifact-configuration/reference
[az-docs]: https://learn.microsoft.com/en-us/azure/artifact-signing/
[az-quick]: https://learn.microsoft.com/en-us/azure/artifact-signing/quickstart
[az-faq]: https://learn.microsoft.com/en-us/azure/artifact-signing/faq
[az-integrations]: https://learn.microsoft.com/en-us/azure/artifact-signing/how-to-signing-integrations
[az-price]: https://azure.microsoft.com/en-us/pricing/details/trusted-signing/
[az-api]: https://prices.azure.com/api/retail/prices?$filter=serviceName%20eq%20%27Trusted%20Signing%27
[certum-shop]: https://shop.certum.eu/code-signing.html
[certum-set]: https://shop.certum.eu/open-source-code-signing.html
[certum-cloud]: https://shop.certum.eu/open-source-code-signing-on-simplysign.html
[certum-docs]: https://support.certum.eu/en/code-signing-required-documents/
