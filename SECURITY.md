# Security Policy

Yutani is designed for display calibration in professional color grading, post-production, and VFX environments, with security practices aligned to the **Motion Picture Association (MPA) Content Security Best Practices** and the **Trusted Partner Network (TPN)** guidelines for studio software applications.

> **Organization & TPN Status:** Yutani is developed and maintained by **Visitant Media LLC**, which holds **TPN Blue Shield** status (MPA Content Security Best Practices self-assessment via TPN+). Yutani itself is distributed as open-source software (Apache-2.0); this policy documents Yutani's security architecture, studio hardening guidance, and vulnerability management SLAs so facility security teams can evaluate and deploy it within TPN-governed workflows.

---

## Supported Versions

Security fixes and dependency updates are provided for the current minor release line:

| Version | Supported |
| :--- | :---: |
| `1.1.x` (latest) | Yes |
| `< 1.1.0` | No |

---

## Reporting a Vulnerability

**Please do not report security vulnerabilities through public GitHub issues, discussions, or pull requests.**

Report suspected security issues privately using either channel:

1. **GitHub Private Vulnerability Reporting (preferred):**
   [https://github.com/seancecolor/yutani/security/advisories/new](https://github.com/seancecolor/yutani/security/advisories/new)
2. **Direct security contact:** `andrew@visitantmedia.com` (please include `[SECURITY] Yutani` in the subject line, and enable end-to-end encryption on the email if available)

Please include:
* Affected Yutani version, Linux distribution, and desktop/compositor version.
* Steps to reproduce or a minimal proof of concept.
* Potential impact (e.g., privilege escalation, udev scope, parser crash, supply-chain issue).

### Triage & Remediation SLAs

To align with MPA/TPN vulnerability management expectations:

| Severity | Initial Acknowledgment | Triage & Remediation Plan | Target Patch Release |
| :--- | :--- | :--- | :--- |
| **Critical** | Within 24 hours | Within **48 hours** | Expedited patch release |
| **High** | Within 48 hours | Within 5 business days | Within 7–14 days |
| **Medium** | Within 5 business days | Within 14 days | Next scheduled release |
| **Low** | Within 5 business days | Next triage cycle | Next scheduled release |

We follow coordinated vulnerability disclosure (typically up to 90 days, or earlier once a fix and advisory are published) and will credit reporters unless anonymity is requested.

---

## Studio & Air-Gapped Security Architecture

Yutani is built to operate safely inside isolated, air-gapped grading suites and content-sensitive enclaves:

* **Zero Network Access & Zero Telemetry:** Yutani includes no networking or HTTP client libraries in the application binary, opens no inbound or outbound sockets, collects no analytics or crash telemetry, and performs no automatic update checks. It runs 100% offline.
* **No Media or Framebuffer Capture:** Yutani never reads client media files, video streams, or desktop framebuffers. It only renders synthetic solid calibration patches on its own Wayland surfaces and reads tristimulus optical measurements from the connected probe.
* **Unprivileged Runtime (Least Privilege):** Yutani runs strictly as a standard unprivileged desktop user and never requires `root` or `sudo` at runtime. Hardware access is scoped via `systemd-logind` `uaccess` udev rules (`/etc/udev/rules.d/60-yutani-colorimeters.rules`, mode `0660`) restricted to known instrument USB vendor/product IDs.
* **Minimal Filesystem Footprint:** Beyond reading DRM EDID descriptors and probe calibration EEPROM/serial metadata, Yutani only writes `.icc` profile files (to `~/.local/share/icc/`, `~/.color/icc/`, or an operator-chosen path) and optional diagnostic text logs when explicitly exported by the user.

---

## Application Hardening Guidelines (TPN / Studio Deployment)

For facilities deploying Yutani onto TPN-controlled workstations or air-gapped grading systems:

1. **Verify Artifact Integrity Before Air-Gap Transfer:**
   Every GitHub Release publishes SHA-256 checksum manifests (`*.sha256`) alongside the tarball, `.rpm`, and `.deb` packages. Verify checksums prior to ingesting packages into an isolated network:
   ```bash
   sha256sum -c yutani-<version>-linux-x86_64.tar.gz.sha256
   ```
2. **Build From Locked Source (Optional):**
   Facilities with strict Software Composition Analysis (SCA) or internal build mandates can audit `Cargo.toml` / `Cargo.lock` and build reproducible offline binaries using `cargo build --release --locked` against an internal vendored crate mirror (`cargo vendor`).
3. **Restrict USB/Serial udev Allowlists:**
   Inspect `/etc/udev/rules.d/60-yutani-colorimeters.rules` before installation and prune rules for colorimeter vendors not used at your facility. Manage udev deployment via your studio configuration management system (Ansible, Puppet, Salt) and pass `--no-udev` to the installer script if preferred.
4. **Control Diagnostic Log Exports:**
   User-exported diagnostic logs contain no image or media content, but do include monitor EDID model strings, probe serial numbers, and measurement data. Review diagnostic logs against your facility's information-handling policy before sharing them externally in bug reports.
5. **Maintain Offline Vulnerability Tracking:**
   Track published advisories on [GitHub Security Advisories](https://github.com/seancecolor/yutani/security/advisories) and update studio workstation images on your facility's standard patch cadence.

---

## Supply Chain & Development Controls

* **Protected Default Branch:** `main` is protected against deletion and force-pushes, with automated Linux build and test verification via GitHub Actions.
* **Locked Dependencies & Automated Alerts:** `Cargo.lock` is committed and enforced in CI/release builds (`--locked`). GitHub Dependabot vulnerability alerts, automated security fixes, and weekly Cargo/Actions update checks are enabled on this repository.
* **Automated Release Provenance:** Official release binaries and `.rpm`/`.deb` packages are built cleanly in ephemeral Linux containers via GitHub Actions with published SHA-256 checksums.
