# Locks, leases, and per-agent undo (M6-02)

## Leases

`chamfer_agent::locks::LockManager` holds time-limited leases per resource.
Resources: `project`, `timeline`, `track:<id>`, `clip:<id>` (case-insensitive).
A `project` or `timeline` lease conflicts with resource leases. Leases expire
after their TTL (default 30 s, max 1 h) and are purged lazily.

Tools:

- `lock_acquire {"tracks": ["V1"], "ttl_ms": 60000, "note": "..."}` — also
  accepts `clips`, `resources`, or `project: true`. Acquiring again as the same
  owner renews. Another owner's lease returns `locked` (HTTP 409) with the
  owner, resource, and remaining time.
- `lock_renew {"tracks": [...], "ttl_ms": ...}` — renews owned leases, or all
  owned leases when no resources are given.
- `lock_release {"tracks": [...]}` — releases owned leases, or all when empty.
- `lock_list` — active leases after expiry cleanup.

Enforcement: `op_apply`, `recipe_run`, `branch_merge`, `keyframe_set`, `undo`
(project-level), and project-level media/caption imports check relevant leases
before mutating. Work on a branch does not lock the main line; merging checks
the merged ops' resources.

Disconnect release: when a WebSocket client in `chamfer-server` disconnects,
`ProjectSession::release_locks_for(actor)` releases every lease it held and
publishes a `locks` event (`released_on_disconnect`).

## Per-agent undo

`undo` with `actor_filter: "<actor>"` (or `scope: "actor"` for the caller)
applies the inverse of that actor's latest not-yet-undone batch as a new
forward batch. Other agents' batches stay intact. The batch must have been
applied through `op_apply`, `recipe_run`, or `branch_merge`. Each source
revision is undone at most once per actor filter.

Tests: `cargo test -p chamfer-agent locks::` and
`cargo test -p chamfer-agent --test m6_tools locks_block_other_agents_and_release_restores_access`,
`per_agent_undo_only_reverts_the_requested_agents_batch`;
`cargo test -p chamfer-server --test server websocket_disconnect_releases_locks_for_other_agents`.
