# Phase 9 licensing security design (implementation gate)

This document records the security contract for the licensing implementation. It is **not** an activation implementation and must not be used to gate a release until the production cryptographic, HTTPS, and DPAPI adapters exist and pass the tests below.

## Trust boundaries

- **Activation server:** the only process allowed to load the Ed25519 signing key. It creates tokens, stores token digests, atomically consumes tokens, and signs claims.
- **Admin CLI:** connects only to the local admin interface or operates against the server's protected token store. It displays a newly created raw token exactly once; `inspect` accepts a token and returns status without printing secrets or signing-key material.
- **Windows client:** embeds only the Ed25519 public key. It generates a random installation ID, sends `{token, installation_id}` once during activation, verifies the signed claims locally, and stores the verified envelope using current-user DPAPI. An activated installation performs no network check during normal startup.

No raw hardware serial, account, transcript, device fingerprint, or other personal data is required. The installation ID is random and is not derived from machine identifiers.

## Token and claim rules

- Generate at least 256 bits from an operating-system CSPRNG. Encode the token in a human-safe alphabet with a visible grouping/check format that does not reduce entropy.
- Store only a cryptographic digest of the token. A salted SHA-256 digest is sufficient for uniformly random 256-bit tokens; use a server-only pepper if operationally managed. Never log tokens, digests, activation request bodies, private keys, or signed payloads containing installation IDs.
- Store `expires_at` at token creation. At activation, under one serialized transaction, require an unexpired, unused token and atomically record `activated_at` plus the installation ID. A token can succeed only once. Reused, expired, malformed, and unknown tokens have indistinguishable external responses where practical.
- Sign a canonical, versioned claim payload containing at minimum `license_id`, `installation_id`, `issued_at`, and `expires_at`. The client rejects unknown versions, malformed/duplicate fields, invalid signatures, a different installation ID, issue times unreasonably in the future, and expired claims.
- Token expiry is an absolute UTC time, not a recurring lease. Once activated, the client must not require network access before that expiry.

## Transport, keys, and local storage

- The activation endpoint must terminate authenticated HTTPS with a maintained TLS implementation. Do not roll a TLS stack or HTTP parser. Production deployment must refuse plaintext connections; a reverse proxy is acceptable only with a documented authenticated upstream boundary.
- Keep the private key in a server-only file/secret store with restrictive OS permissions, atomic rotation procedures, and backups that do not enter client packages. Do not put it in source, build metadata, environment dumps, or admin output. Pin the public key in the client and define a deliberate key-rotation/version migration before release.
- Protect the client license envelope and random installation ID with Windows DPAPI `CRYPTPROTECT_LOCAL_MACHINE` **off** and current-user scope **on**. Treat DPAPI failure as a clear activation/storage error; never silently fall back to plaintext. Use atomic file replacement and restrictive profile-directory ACLs.
- The server token store needs an atomic consume operation across concurrent requests. A flat-file store is adequate only for a single server process with an OS lock and crash-safe replace; multiple server instances require a transactional shared store. This licensing server store is not application transcript history and must contain no dictation text.
- Recovery/licensing UI must not display or log token material except the one-time admin create response. Activation status may expose product, validity dates, and a short non-secret license identifier.

## Rate limits and abuse controls

Rate-limit by source address and token-digest bucket, bound request size and connection time, reject malformed inputs before expensive work, and return generic activation failures. Keep counters in memory only if the deployment is explicitly single-instance; otherwise use a shared limiter. HTTPS access logs must redact request bodies, authorization headers, and query strings that could contain tokens.

## Reinstall, replacement, and offline limitations

A reinstall that deletes the DPAPI-protected installation identity is a different installation and cannot reuse the consumed token. Device replacement or lost profile data requires an administrator-issued replacement/revocation procedure; support staff must not recover or ask for raw hardware serials. There is no silent transfer and no automatic network dependency after activation.

Offline expiry is best-effort, not tamper-proof. A user who can change the system clock, restore an old VM snapshot, or modify the client may bypass or confuse local expiry checks. Persist a DPAPI-protected `last_seen_utc` high-water mark and flag significant rollback (for example, more than five minutes) for a clear warning and policy decision. Snapshot restoration can roll back that high-water mark too. Offline revocation cannot be guaranteed before a client reconnects. Neither limitation should be described as impossible to bypass.

A valid activation does not change TinyASR/model or other third-party license obligations recorded in `src/license`.

## Required implementation/test gates

Use maintained cryptography/TLS crates for Ed25519, CSPRNG, token hashing, and HTTPS. Never substitute test crypto or handwritten cryptography in release builds. Add tests for: valid activation; concurrent/reused token; expiry at server and client; malformed and modified claims; invalid signature; installation mismatch; DPAPI protect/unprotect failure; significant clock rollback; valid offline startup; server unavailable after activation; rate limiting; key absence from client artifacts; and server log redaction. Windows-only DPAPI and foreground application integration tests must run on Windows before acceptance.

## Current environment blocker

The repository currently has no Ed25519, SHA-256, CSPRNG, or TLS dependencies vendored, and no `cargo`/`rustc` executable is available in this workspace. The repository's dependency policy requires exact pinned, vendored sources. Implementing a fake signer, ad-hoc hash, plaintext fallback, or uncompiled cryptographic integration would create a misleading security boundary, so those are explicitly rejected. This gate must be resolved before implementing or claiming Phase 9 acceptance.
