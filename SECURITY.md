# Security policy

## Supported versions

| Version | Supported |
| --- | --- |
| Latest release | :white_check_mark: |
| Older releases | :x: |

WinApps-Manager is pre-1.0. Fixes go into the next release rather than being
backported.

## Reporting a vulnerability

Report privately through GitHub, not in a public issue:

1. Open the [Security tab](https://github.com/acebmxer/winapps_manager/security)
   of this repository.
2. Choose **Report a vulnerability**.
3. Describe the issue, how to reproduce it, and what an attacker gains.

Expect an acknowledgement within a few days. Please give a reasonable window
for a fix before disclosing publicly.

## Scope

In scope: how the app stores and passes the Windows account password; the
local service the app talks to inside the Windows machine and how it is
authenticated; the ports the Windows machine opens on your computer; the
FreeRDP command lines the app builds; the update check, download and
signature verification; anything that lets another program or user on the
machine run commands through the app.

Out of scope: problems in Podman, Docker, FreeRDP, the Windows image or Windows itself,
and anything requiring an attacker to already have your password or root.
