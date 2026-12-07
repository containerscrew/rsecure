# Architecture

Visual map of how `rsecure` flows internally, from the CLI entry point down to the
AES-256-GCM STREAM core. Diagrams are [Mermaid](https://mermaid.js.org/) so GitHub
renders them inline and they version alongside the code.

> Keep these in sync with the source. They were derived from the call graph in
> `src/` — see [`AGENTS.md`](../AGENTS.md) for the module layout and
> [`SECURITY.md`](../SECURITY.md) for the cryptographic details and on-disk format.

## Call flow

High-level map of the calls: entry point → CLI parsing → subcommand dispatch → key
resolution (keyfile vs Argon2id passphrase) → per-file HKDF subkey → AES-GCM STREAM.

```mermaid
flowchart TD
    main["main()<br/>src/main.rs"] --> parse["RsecureCliArgs::parse() — clap"]
    parse --> cmd{"match Commands"}

    cmd -->|CreateKey| ck["create_key::run<br/>write 32-byte AES-256 key"]
    cmd -->|Encrypt| enc["encrypt_file::run"]
    cmd -->|Decrypt| dec["decrypt_file::run"]
    enc --> preview["--dry-run: list inputs without changes"]
    dec --> preview

    %% --- master key resolution (shared) ---
    subgraph KEY["Master key resolution"]
      opk["open_private_key<br/>(-p keyfile)"]
      pp["prompt_passphrase"]
      argon["derive_master_key_argon2<br/>Argon2id · src/crypto.rs"]
    end
    enc --> KEY
    dec --> KEY
    enc --> argon

    %% --- file / directory fan-out (rayon) ---
    enc --> fe{"is_file / is_dir"}
    dec --> fd{"is_file / is_dir"}
    fe --> encs["encrypt_file_stream"] --> etp["encrypt_to_path"]
    fd --> decs["decrypt_file_stream"] --> dtp["decrypt_to_path"]

    %% --- --hide-name output naming (encrypt) ---
    encs -->|--hide-name| opq["opaque_enc_path<br/>random 32-hex .enc name"]

    %% --- decrypt: read header, pick subkey version ---
    dtp --> ph["parse_header<br/>src/format.rs"] --> ver{"version?"}
    dtp --> resolve["DecryptContext::resolve_master_key_for"]
    resolve -->|passphrase; cache miss| argon
    resolve --> limits["Check Argon2 limits unless explicitly overridden"]
    ver -->|v1| gcmD
    ver -->|v2| dv2["derive_subkey_v2 (HKDF)"]
    ver -->|v3| dv3["derive_subkey_v3 (HKDF)"]

    %% --- encrypt: always v3 ---
    etp -->|--hide-name| np["prepend [u32 len][name]<br/>to plaintext · FLAG_ENCRYPTED_NAME"]
    etp --> dv3e["derive_subkey_v3<br/>HKDF-SHA256 · per-file subkey"]

    %% --- AES-GCM STREAM core ---
    dv3e --> gcmE["AES-256-GCM STREAM<br/>EncryptorBE32 · 128 KiB chunks<br/>header bound as AAD"]
    dv2 --> gcmD["drive_decrypt_loop<br/>AES-256-GCM STREAM (decrypt)<br/>requires terminal encrypt_last<br/>(truncation → error)"]
    dv3 --> gcmD
    gcmD -->|has_encrypted_name| nsw["NameStrippingWriter<br/>peel name → validate_embedded_name<br/>→ recovered_dest"]
```

## Decrypt sequence

Temporal ordering of a single-file decrypt. The header is read first because it
carries the format version, the keyfile/passphrase flag, the HKDF salt, and (in
passphrase mode) the Argon2 parameters and salt needed to reconstruct the master key.

```mermaid
sequenceDiagram
    autonumber
    actor U as User
    participant M as main / clap
    participant R as decrypt_file::run
    participant F as file_ops
    participant D as DecryptContext
    participant H as format::parse_header
    participant K as crypto (Argon2id + HKDF)
    participant G as AES-256-GCM STREAM

    U->>M: rsecure decrypt -s file.enc [-p key | --passphrase]
    M->>R: dispatch Commands::Decrypt
    R->>F: open_private_key or prompt_passphrase as needed
    Note over R: Select file or directory; build DecryptContext

    loop each .enc file
        R->>H: parse_header(file)
        H-->>R: version and applicable header fields
        R->>D: resolve_master_key_for(header)
        alt v3 passphrase mode, cache miss
            Note over D: Check resource limits unless explicitly overridden
            D->>K: derive_master_key_argon2(pass, salt, params)
            K-->>D: derived master key
        else keyfile mode or passphrase cache hit
            Note over D: Use available key or cached derivation
        end
        D-->>R: master key
        alt v2 or v3
            R->>K: derive_subkey_v2/v3(master_key, hkdf_salt)
            K-->>R: per-file AES-256 subkey
            Note over R,G: Header bytes are authenticated as AAD
        else v1 legacy
            Note over R,G: Use master key and stored nonce; no header AAD
        end
        R->>G: drive_decrypt_loop (header chunk size, or 128 KiB for v1)
        Note over R,G: stream must end on encrypt_last;<br/>EOF at a chunk boundary → truncation error
        G-->>R: plaintext chunks (verify tag per chunk)
        opt FLAG_ENCRYPTED_NAME set
            Note over R: NameStrippingWriter peels [u32 len][name],<br/>validate_embedded_name, restore original name
        end
        Note over R: Publish temporary file without replacing an existing destination
        opt -r and successful publication
            R->>R: Remove source .enc
        end
    end
```

## Regenerating these diagrams

The call structure is indexed in `codebase-memory`. To refresh after code changes,
re-index the repo and re-derive the flow with `trace_path` / `search_graph` rather
than editing the Mermaid by hand:

```text
index_repository(repo_path=".")
trace_path(function_name="main", direction="outbound", depth=4)
```
