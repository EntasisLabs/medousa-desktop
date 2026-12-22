# SSH file transfer permissions (native desktop)

Requires the daemon contract introduced at `eee3138e50918bcf17a64d24fa0b7a1362b55a15`.
Open **Settings → Connection → SSH servers**, then **Files…** beside the saved
server. Make sure it is the intended workshop, owner/profile and SSH server.
File grants are owner/target scoped, across sessions; no session-specific grant
is available. Agent access must already be enabled and is independently managed.

For an upload on the local POSIX workshop, select **Upload → Choose file…** and
choose one exact file. The app calculates the byte count and SHA-256 by streaming
that file; it does not import its contents into chat or send them to the daemon.
Enter the absolute remote filename (including its existing parent directory).
Select **Review grant…**, check both exact paths, size and digest, then **Confirm
permission change**. Repeat for additional files. The list is refreshed after
updates; use **Refresh grants** to reread it. **Revoke…** also requires confirmation.

For a download, select **Download → Choose destination…**, pick a new local
filename in an existing directory, enter the exact remote source path, the exact
byte count (not a maximum) and independently verified lowercase SHA-256. Review
and confirm. For a remote workshop or a device without POSIX paths, enter the
workshop's exact POSIX file path, byte count and digest manually; a device file
picker would select the wrong filesystem. A maximum of 512 MiB per file applies.
Neither upload nor download grants start a transfer or overwrite a destination.

## Offline Cargo archives

In the Mac file picker, press **⌘⇧G** and enter `~/.cargo/registry/cache/`. Open
the registry's cache directory containing the locked archive, then select exactly
`ctutils-0.4.9.crate` (39,270 bytes). Enter the exact Cargo cache destination on
`linux-mini`, including the filename. Compare the computed digest against the
corresponding `Cargo.lock` checksum before confirming. Repeat with
`rustls-0.23.48.crate` (387,221 bytes). Use the runner's actual registry cache
path; do not assume the Mac cache's directory name is the same. Both destination
parents must already exist and the destination files must not exist.

The daemon allows absolute POSIX paths, not only its data directory. It refuses
symlinks in the local path, hard-linked source files, special files and invalid
StorePath segments. If the original archive is rejected, use Finder to copy
only that exact archive into a private ordinary directory under your home (for
example a new `Transfer Staging` directory); choose the copy and verify its digest
against the lockfile. No automatic staging or broad directory grant is performed.
Keep the selected files until the transfer receipts are verified. After both
permissions are listed, ask Medousa in chat to perform the exact uploads and
verify the receipts. Revoke when finished; revocation does not cancel transfers
already dispatched. Turning off Agents clears all file grants for that target.

## API limitations

The authenticated operator routes are `GET /v1/ssh/targets` and
`POST /v1/ssh/targets/{id}/access`. The latter replaces the complete grant array.
The app checks a fresh list against the reviewed snapshot immediately before
replacing it; it refuses stale changes. The daemon does not expose compare-and-swap
or a policy revision, so simultaneous operator edits between GET and POST are not
atomic. Avoid concurrent edits to a target. Normal agent-access updates omit the
array, preserving grants when enabling access; disabling clears them by contract.
