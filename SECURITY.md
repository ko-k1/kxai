# Security Policy

## Supported versions

koteli has one release line. Security fixes go to `dev` and ship in the
next release; older releases do not receive backports.

| Version | Supported |
|---|---|
| `dev` (unreleased) | Yes |
| 0.2.0-rc.3, 0.2.0-rc.2, 0.2.0-rc.1, 0.1.0 | Fixed by upgrading to the next release |

## Reporting a vulnerability

Please do not report a vulnerability in a public issue, pull request, or
discussion.

1. Report it privately through a GitHub security advisory: on the repository's
   **Security** tab, choose **Advisories** → **Report a vulnerability**.
2. If that option is not offered, open an issue titled "Security contact
   request" with no technical details, and the maintainer will arrange a
   private channel.

Include what you can of:

- the affected component (`kotelid`, `koteli-cli`, the TUI, `koteli-gui`, or a
  crate) and version or commit;
- steps to reproduce, or a proof of concept;
- the impact you expect, and any configuration it depends on (provider, OCI
  shell isolation, ports).

You should get an acknowledgement within 7 days. Once a fix is ready it is
released and the advisory is published, crediting you unless you ask
otherwise.

## Scope

The [security model](docs/core/security-model.md) says what koteli defends
and what it trusts. Reports are especially useful for:

- bypasses of daemon client authentication (the per-start token, the HTTP
  session cookie, or the loopback `Host`/`Origin` checks);
- escaping the project path boundary or the agent ignore rules;
- tool calls that run destructive operations without the confirmation the
  model requires;
- secrets leaking into logs, events, or public data types.

These are documented limits rather than vulnerabilities:

- koteli, its configuration, the current user account, and same-user
  processes are trusted;
- OCI shell isolation is not a tenant boundary around the daemon or the model
  provider;
- the items under "Audit and known gaps" in the security model, such as the
  lack of a syscall sandbox or guaranteed prompt-injection detection.
