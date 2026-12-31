# Security Policy

## Reporting a vulnerability

Please report security issues privately through GitHub's
[private vulnerability reporting](https://github.com/cubiix3/Kova-Screen/security/advisories/new)
rather than opening a public issue.

Include what you can: affected version, Windows build, steps to reproduce, and
what an attacker gains. A proof of concept helps but is not required.

Expect an acknowledgement within a few days. Supported version: the latest
release.

## Threat model

Kova Screen is a local desktop application. It has no server component, no
account system and no telemetry, so the interesting attack surface is small.

| Surface | Handling |
| --- | --- |
| The vgy.me user key | Stored in Windows Credential Manager, never in a file. It can be saved, replaced and removed; the settings only show that one exists. Never part of an error message. The app writes no log. |
| Upload deletion links | A capability: anyone holding one can delete the upload. Stored in the local history database and never shown. |
| Upload requests | WinHTTP with the Windows certificate checks, HTTPS only, to vgy.me only (tests can name a local server with `KOVA_UPLOAD_URL`). Redirects are not followed. Bounded timeouts, a maximum upload size and a cap on how much of a response is read. Blood's own TLS is not used, because its authors mark it as unaudited. |
| Response parsing | A changed or hostile response produces a message. Links must use HTTPS, and a deletion link is only followed to vgy.me. |
| Filenames | The filename template becomes a path. It is reduced to a single component: separators, control characters and reserved device names are replaced, so a template cannot leave the capture folder. |
| Saved files | New captures never replace an existing file. Deleting moves files to the Recycle Bin. |
| The multipart body | The filename is escaped before it enters a header, so it cannot inject header lines or break out of its quoting. |
| DLL loading | Libraries are loaded from the Windows system folder only, so a DLL placed next to the setup in the download folder is not picked up. |
| Setup | Per user, without administrator rights. The attached files are accepted only under their three expected names. Removal deletes only what was installed. |

If you find a path that leaks
one, that is a valid report even without a full exploit.

## Out of scope

- An attacker who already has code execution as your user. They can read the
  credential vault, the capture folder and the clipboard directly; nothing here
  defends against that.
- Screenshots containing sensitive information. Kova Screen captures what you
  point it at and does not inspect the contents.
- The security of vgy.me itself, or of anything you choose to upload there.

## Dependencies

The app uses the Blood standard library, Blood's `image` package and Windows
components. `package.lock` pins the package by commit and hash;
`scripts/setup.ps1` pins the compiler and LLVM by SHA-256. Blood is a young
language, so memory errors in the parts that call Windows are possible: reports
about them are welcome.

The releases are not signed with a certificate. Compare the hash with
`SHA256SUMS.txt`.
