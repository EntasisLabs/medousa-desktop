# SSH file transfer permissions (native)

Settings → Connection → SSH servers shows File transfers per server, separately
from SSH command access. The intended policy is Off, Full (bidirectional under
the workshop and server OS accounts), or Restricted. Restricted rules pair a
workshop path and a server path, each an exact file or recursive directory; both
paths must match one rule. Empty restrictions deny all. Legacy exact grants are
shown without converting their digest, size or direction constraints into rules.

## Integration gate

The coordinating daemon's observed contract lists `transfer_policy` in each
SSH target summary and accepts a tagged policy at
`POST /v1/ssh/targets/{id}/transfer-policy`. It does not currently expose atomic
compare-and-set. Native therefore permits only an unconditional Off update,
which cannot widen a concurrent policy. Full and whitelist replacement controls
are disabled and explain why. A read-before-write check cannot fix this race.
No fallback to the legacy `/access` grant array is made. Older daemon summaries
without `transfer_policy` are explicitly unsupported; existing legacy grants
are displayed, not silently widened or rewritten.

To complete integration, the daemon must expose a policy revision and require
that revision in an atomic replacement request (or equivalent CAS). Native must
send the revision from the reviewed snapshot, reject conflicts without retrying,
and refresh the authoritative record after success or failure. The daemon must
also define revocation behavior for active transfers. Do not remove the safety
gate before those contracts are confirmed.
