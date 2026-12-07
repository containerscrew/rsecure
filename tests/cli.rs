use aes_gcm::aead::stream::EncryptorBE32;
use aes_gcm::{Aes256Gcm, KeyInit};
use assert_cmd::cargo::cargo_bin_cmd;
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use tempfile::tempdir;

#[test]
fn encrypt_and_decrypt_single_file_roundtrip() {
    let dir = tempdir().unwrap();

    let key_path = dir.path().join("key.bin");
    let file_path = dir.path().join("secret.txt");
    let enc_path = dir.path().join("secret.txt.enc");

    fs::write(&file_path, b"hola mundo secreto").unwrap();

    cargo_bin_cmd!("rsecure")
        .args(["create-key", "-o", key_path.to_str().unwrap()])
        .assert()
        .success();

    assert!(key_path.exists());

    cargo_bin_cmd!("rsecure")
        .args([
            "encrypt",
            "-p",
            key_path.to_str().unwrap(),
            "-s",
            file_path.to_str().unwrap(),
        ])
        .assert()
        .success();

    assert!(enc_path.exists());

    fs::remove_file(&file_path).unwrap();
    cargo_bin_cmd!("rsecure")
        .args([
            "decrypt",
            "-p",
            key_path.to_str().unwrap(),
            "-s",
            enc_path.to_str().unwrap(),
        ])
        .assert()
        .success();

    let decrypted = fs::read(&file_path).unwrap();
    assert_eq!(decrypted, b"hola mundo secreto");
}

#[test]
fn encrypt_decrypt_roundtrip_multi_chunk() {
    let dir = tempdir().unwrap();

    let key_path = dir.path().join("key.bin");
    let file_path = dir.path().join("big.bin");
    let enc_path = dir.path().join("big.bin.enc");

    // 320 KiB: spans 3 STREAM chunks (CHUNK_SIZE = 128 KiB) so we exercise both
    // encrypt_next() and encrypt_last() paths under a single nonce salt.
    let mut data = vec![0u8; 320 * 1024];
    for (i, b) in data.iter_mut().enumerate() {
        *b = (i % 251) as u8;
    }
    fs::write(&file_path, &data).unwrap();

    cargo_bin_cmd!("rsecure")
        .args(["create-key", "-o", key_path.to_str().unwrap()])
        .assert()
        .success();

    cargo_bin_cmd!("rsecure")
        .args([
            "encrypt",
            "-p",
            key_path.to_str().unwrap(),
            "-s",
            file_path.to_str().unwrap(),
        ])
        .assert()
        .success();

    assert!(enc_path.exists());

    fs::remove_file(&file_path).unwrap();
    cargo_bin_cmd!("rsecure")
        .args([
            "decrypt",
            "-p",
            key_path.to_str().unwrap(),
            "-s",
            enc_path.to_str().unwrap(),
        ])
        .assert()
        .success();

    let decrypted = fs::read(&file_path).unwrap();
    assert_eq!(decrypted, data);
}

#[test]
fn decrypts_legacy_v1_aes_gcm_file() {
    // Files produced by rsecure <= 0.5.0 had no magic header: just 7 random
    // nonce bytes followed by AES-256-GCM STREAM ciphertext. Construct one
    // here and verify the current binary still decrypts it.
    let dir = tempdir().unwrap();

    let key_path = dir.path().join("key.bin");
    let enc_path = dir.path().join("oldfile.txt.enc");
    let dest_path = dir.path().join("oldfile.txt");

    let key_bytes = [0x42u8; 32];
    fs::write(&key_path, key_bytes).unwrap();

    let payload = b"plaintext encrypted with rsecure 0.5.0 legacy format" as &[u8];

    // Fixed nonce that does not collide with the v2 magic "RSEC".
    let nonce: [u8; 7] = [0xDE, 0xAD, 0xBE, 0xEF, 0x00, 0x00, 0x00];

    let key = aes_gcm::Key::<Aes256Gcm>::from_slice(&key_bytes);
    let cipher = Aes256Gcm::new(key);
    let encryptor = EncryptorBE32::from_aead(cipher, &nonce.into());
    let ciphertext = encryptor.encrypt_last(payload).unwrap();

    let mut f = fs::File::create(&enc_path).unwrap();
    f.write_all(&nonce).unwrap();
    f.write_all(&ciphertext).unwrap();
    drop(f);

    cargo_bin_cmd!("rsecure")
        .args([
            "decrypt",
            "-p",
            key_path.to_str().unwrap(),
            "-s",
            enc_path.to_str().unwrap(),
        ])
        .assert()
        .success();

    let decrypted = fs::read(&dest_path).unwrap();
    assert_eq!(decrypted.as_slice(), payload);
}

#[test]
fn exclude_dir_matches_components_not_substrings() {
    // Old behavior: -e .git used path.contains(".git") and would also exclude
    // files like forgit.txt or anything inside .github/. New behavior matches
    // single path components only.
    let dir = tempdir().unwrap();
    let key_path = dir.path().join("key.bin");
    let root = dir.path().join("tree");

    // Layout:
    //   tree/.git/config         — excluded (component matches)
    //   tree/.github/workflows.yml — NOT excluded (component is ".github")
    //   tree/forgit.txt          — NOT excluded (component is "forgit.txt")
    //   tree/keep/file.txt       — NOT excluded
    fs::create_dir_all(root.join(".git")).unwrap();
    fs::create_dir_all(root.join(".github")).unwrap();
    fs::create_dir_all(root.join("keep")).unwrap();
    fs::write(root.join(".git/config"), b"should be excluded").unwrap();
    fs::write(root.join(".github/workflows.yml"), b"should be encrypted").unwrap();
    fs::write(root.join("forgit.txt"), b"should be encrypted").unwrap();
    fs::write(root.join("keep/file.txt"), b"should be encrypted").unwrap();

    cargo_bin_cmd!("rsecure")
        .args(["create-key", "-o", key_path.to_str().unwrap()])
        .assert()
        .success();

    cargo_bin_cmd!("rsecure")
        .args([
            "encrypt",
            "-p",
            key_path.to_str().unwrap(),
            "-s",
            root.to_str().unwrap(),
            "-e",
            ".git",
        ])
        .assert()
        .success();

    // Excluded → no .enc produced; plaintext untouched.
    assert!(root.join(".git/config").exists());
    assert!(!root.join(".git/config.enc").exists());

    // Not excluded → .enc produced.
    assert!(root.join(".github/workflows.yml.enc").exists());
    assert!(root.join("forgit.txt.enc").exists());
    assert!(root.join("keep/file.txt.enc").exists());
}

#[test]
fn passphrase_roundtrip() {
    // encrypt --passphrase prompts twice (passphrase + confirm). decrypt
    // prompts once. rpassword reads from stdin when there's no TTY, so we
    // pipe the passphrase via write_stdin.
    let dir = tempdir().unwrap();
    let file_path = dir.path().join("secret.txt");
    let enc_path = dir.path().join("secret.txt.enc");

    let plaintext: &[u8] = b"mensaje protegido por una passphrase";
    fs::write(&file_path, plaintext).unwrap();

    let pass = "MiContrasenya-42!\n";

    cargo_bin_cmd!("rsecure")
        .args(["encrypt", "--passphrase", "-s", file_path.to_str().unwrap()])
        .write_stdin(format!("{pass}{pass}"))
        .assert()
        .success();
    assert!(enc_path.exists());
    assert!(
        file_path.exists(),
        "encrypt without -r preserves the source"
    );

    fs::remove_file(&file_path).unwrap();

    cargo_bin_cmd!("rsecure")
        .args(["decrypt", "-s", enc_path.to_str().unwrap()])
        .write_stdin(pass)
        .assert()
        .success();

    let decrypted = fs::read(&file_path).unwrap();
    assert_eq!(decrypted.as_slice(), plaintext);
}

#[test]
fn wrong_passphrase_fails_with_no_plaintext_leak() {
    let dir = tempdir().unwrap();
    let file_path = dir.path().join("secret.txt");
    let enc_path = dir.path().join("secret.txt.enc");

    let plaintext: &[u8] = b"datos protegidos por contrasenya";
    fs::write(&file_path, plaintext).unwrap();

    cargo_bin_cmd!("rsecure")
        .args(["encrypt", "--passphrase", "-s", file_path.to_str().unwrap()])
        .write_stdin("contrasenya-real\ncontrasenya-real\n")
        .assert()
        .success();

    fs::remove_file(&file_path).unwrap();

    cargo_bin_cmd!("rsecure")
        .args(["decrypt", "-s", enc_path.to_str().unwrap()])
        .write_stdin("contrasenya-mal\n")
        .assert()
        .failure();

    assert!(
        !file_path.exists(),
        "wrong passphrase must not produce plaintext on disk"
    );
    assert!(
        enc_path.exists(),
        "encrypted file must be preserved on failure"
    );
}

#[test]
fn decrypt_fails_when_v2_header_is_tampered() {
    // The v2 header (magic + version + chunk_size + hkdf_salt) is bound to every
    // chunk's GCM tag via AAD. Flipping a single bit in the header — here, in
    // the chunk_size field at offset 5 — must make decryption fail with an
    // auth error and a non-zero exit status.
    let dir = tempdir().unwrap();

    let key_path = dir.path().join("key.bin");
    let file_path = dir.path().join("secret.txt");
    let enc_path = dir.path().join("secret.txt.enc");

    let payload: &[u8] = b"contenido legitimo que no debe descifrarse si alguien toca la cabecera";
    fs::write(&file_path, payload).unwrap();

    cargo_bin_cmd!("rsecure")
        .args(["create-key", "-o", key_path.to_str().unwrap()])
        .assert()
        .success();

    cargo_bin_cmd!("rsecure")
        .args([
            "encrypt",
            "-p",
            key_path.to_str().unwrap(),
            "-s",
            file_path.to_str().unwrap(),
        ])
        .assert()
        .success();

    // Remove the plaintext so we can detect any unauthorized recovery.
    fs::remove_file(&file_path).unwrap();

    // Flip one bit inside the chunk_size field (byte offset 5).
    let mut enc_file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&enc_path)
        .unwrap();
    enc_file.seek(SeekFrom::Start(5)).unwrap();
    let mut byte = [0u8; 1];
    enc_file.read_exact(&mut byte).unwrap();
    byte[0] ^= 0x01;
    enc_file.seek(SeekFrom::Start(5)).unwrap();
    enc_file.write_all(&byte).unwrap();
    drop(enc_file);

    cargo_bin_cmd!("rsecure")
        .args([
            "decrypt",
            "-p",
            key_path.to_str().unwrap(),
            "-s",
            enc_path.to_str().unwrap(),
        ])
        .assert()
        .failure();

    // Failed authentication must not leave plaintext at the final path.
    assert!(
        !file_path.exists(),
        "atomic decrypt must not leave partial plaintext after auth failure"
    );
    // The encrypted source must be preserved on failure (we only remove it on
    // a clean rename).
    assert!(
        enc_path.exists(),
        "source .enc must be preserved on failure"
    );
}

#[test]
fn encrypt_with_key_path_pointing_at_directory_gives_clear_error() {
    let dir = tempdir().unwrap();

    let key_dir = dir.path().join("not_a_key");
    fs::create_dir(&key_dir).unwrap();
    let file_path = dir.path().join("secret.txt");
    fs::write(&file_path, b"hola mundo secreto").unwrap();

    cargo_bin_cmd!("rsecure")
        .args([
            "encrypt",
            "-p",
            key_dir.to_str().unwrap(),
            "-s",
            file_path.to_str().unwrap(),
        ])
        .assert()
        .failure()
        .stderr(predicates::str::contains("is a directory"));
}

#[test]
fn decrypt_rejects_ciphertext_truncated_at_chunk_boundary() {
    // STREAM seals the final segment with `encrypt_last`; a well-formed file
    // always ends on that segment. Cutting the ciphertext at a chunk boundary
    // leaves it ending on an `encrypt_next` chunk, which must be rejected as a
    // truncation instead of silently yielding a partial plaintext.
    const CHUNK: u64 = 131_072;
    const TAG: u64 = 16;

    let dir = tempdir().unwrap();
    let key_path = dir.path().join("key.bin");
    let file_path = dir.path().join("secret.bin");
    let enc_path = dir.path().join("secret.bin.enc");
    let dec_path = dir.path().join("secret.bin"); // decrypt trims .enc back to this

    // Exactly two full chunks so the truncation lands on a clean boundary.
    let payload = vec![0x5au8; (CHUNK * 2) as usize];
    fs::write(&file_path, &payload).unwrap();

    cargo_bin_cmd!("rsecure")
        .args(["create-key", "-o", key_path.to_str().unwrap()])
        .assert()
        .success();

    cargo_bin_cmd!("rsecure")
        .args([
            "encrypt",
            "-p",
            key_path.to_str().unwrap(),
            "-s",
            file_path.to_str().unwrap(),
        ])
        .assert()
        .success();

    // Remove the plaintext so any recovered bytes must come from the ciphertext.
    fs::remove_file(&file_path).unwrap();

    // Drop the trailing `encrypt_next` chunk (CHUNK + TAG) plus the empty
    // `encrypt_last` tag (TAG), leaving header + first chunk only.
    let full_len = fs::metadata(&enc_path).unwrap().len();
    let enc_file = fs::OpenOptions::new().write(true).open(&enc_path).unwrap();
    enc_file.set_len(full_len - CHUNK - TAG - TAG).unwrap();
    drop(enc_file);

    cargo_bin_cmd!("rsecure")
        .args([
            "decrypt",
            "-p",
            key_path.to_str().unwrap(),
            "-s",
            enc_path.to_str().unwrap(),
        ])
        .assert()
        .failure()
        .stderr(predicates::str::contains("truncated"));

    // No partial plaintext must survive at the final destination.
    assert!(
        !dec_path.exists(),
        "truncated ciphertext must not yield a partial plaintext"
    );
}

#[test]
fn hide_name_writes_opaque_file_and_restores_original_name() {
    let dir = tempdir().unwrap();
    let key_path = dir.path().join("key.bin");
    let secret = dir.path().join("carta_despido.pdf");
    let payload = b"contenido confidencial que no debe revelar su nombre";
    fs::write(&secret, payload).unwrap();

    cargo_bin_cmd!("rsecure")
        .args(["create-key", "-o", key_path.to_str().unwrap()])
        .assert()
        .success();

    // Encrypt hiding the name and removing the original.
    cargo_bin_cmd!("rsecure")
        .args([
            "encrypt",
            "-p",
            key_path.to_str().unwrap(),
            "-s",
            secret.to_str().unwrap(),
            "--hide-name",
            "-r",
        ])
        .assert()
        .success();

    // The original is gone and the only .enc must NOT reveal the name.
    assert!(!secret.exists(), "original file should have been removed");
    let enc: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "enc"))
        .collect();
    assert_eq!(enc.len(), 1, "exactly one .enc expected");
    let enc_name = enc[0].file_name().unwrap().to_string_lossy().into_owned();
    assert!(
        !enc_name.contains("carta_despido"),
        "opaque name must not leak the original filename, got {enc_name}"
    );

    // Decrypt: the original filename and contents must come back.
    cargo_bin_cmd!("rsecure")
        .args([
            "decrypt",
            "-p",
            key_path.to_str().unwrap(),
            "-s",
            enc[0].to_str().unwrap(),
        ])
        .assert()
        .success();

    assert!(secret.exists(), "original filename should be restored");
    assert_eq!(fs::read(&secret).unwrap(), payload);
}

#[test]
fn existing_outputs_and_key_are_never_overwritten() {
    let dir = tempdir().unwrap();
    let key = dir.path().join("key");
    let source = dir.path().join("data");
    let encrypted = dir.path().join("data.enc");
    fs::write(&key, [7u8; 32]).unwrap();
    fs::write(&source, b"source").unwrap();
    fs::write(&encrypted, b"existing").unwrap();

    cargo_bin_cmd!("rsecure")
        .args(["create-key", "-o", key.to_str().unwrap()])
        .assert()
        .failure();
    cargo_bin_cmd!("rsecure")
        .args([
            "encrypt",
            "-r",
            "-p",
            key.to_str().unwrap(),
            "-s",
            source.to_str().unwrap(),
        ])
        .assert()
        .failure();
    assert_eq!(fs::read(&key).unwrap(), [7u8; 32]);
    assert_eq!(fs::read(&source).unwrap(), b"source");
    assert_eq!(fs::read(&encrypted).unwrap(), b"existing");
}

#[test]
fn decrypt_does_not_replace_existing_plaintext() {
    let dir = tempdir().unwrap();
    let key = dir.path().join("key");
    let source = dir.path().join("data");
    let encrypted = dir.path().join("data.enc");
    fs::write(&key, [7u8; 32]).unwrap();
    fs::write(&source, b"original").unwrap();
    cargo_bin_cmd!("rsecure")
        .args([
            "encrypt",
            "-p",
            key.to_str().unwrap(),
            "-s",
            source.to_str().unwrap(),
        ])
        .assert()
        .success();
    fs::write(&source, b"existing").unwrap();
    cargo_bin_cmd!("rsecure")
        .args([
            "decrypt",
            "-r",
            "-p",
            key.to_str().unwrap(),
            "-s",
            encrypted.to_str().unwrap(),
        ])
        .assert()
        .failure();
    assert_eq!(fs::read(&source).unwrap(), b"existing");
    assert!(encrypted.exists());
}

#[test]
fn directory_encryption_skips_key_and_reports_failures() {
    let dir = tempdir().unwrap();
    let key = dir.path().join("key");
    let source = dir.path().join("data");
    let encrypted = dir.path().join("data.enc");
    fs::write(&key, [7u8; 32]).unwrap();
    fs::write(&source, b"source").unwrap();
    fs::write(&encrypted, b"existing").unwrap();
    cargo_bin_cmd!("rsecure")
        .args([
            "encrypt",
            "-r",
            "-p",
            key.to_str().unwrap(),
            "-s",
            dir.path().to_str().unwrap(),
        ])
        .assert()
        .failure()
        .stdout(predicates::str::contains("1 failed"));
    assert_eq!(fs::read(&key).unwrap(), [7u8; 32]);
    assert!(source.exists());
    assert_eq!(fs::read(encrypted).unwrap(), b"existing");
}

#[cfg(unix)]
#[test]
fn directory_encryption_skips_hardlinked_key() {
    let dir = tempdir().unwrap();
    let key = dir.path().join("key");
    let alias = dir.path().join("alias");
    fs::write(&key, [7u8; 32]).unwrap();
    fs::hard_link(&key, &alias).unwrap();
    cargo_bin_cmd!("rsecure")
        .args([
            "encrypt",
            "-r",
            "-p",
            key.to_str().unwrap(),
            "-s",
            dir.path().to_str().unwrap(),
        ])
        .assert()
        .success();
    assert_eq!(fs::read(&key).unwrap(), [7u8; 32]);
    assert_eq!(fs::read(&alias).unwrap(), [7u8; 32]);
}

#[test]
fn dry_run_lists_inputs_without_prompting_or_writing() {
    let dir = tempdir().unwrap();
    let source = dir.path().join("data");
    fs::write(&source, b"source").unwrap();
    cargo_bin_cmd!("rsecure")
        .args([
            "encrypt",
            "--passphrase",
            "--dry-run",
            "-r",
            "-s",
            source.to_str().unwrap(),
        ])
        .assert()
        .success()
        .stdout(predicates::str::contains("Would encrypt:"));
    assert_eq!(fs::read(&source).unwrap(), b"source");
    assert!(!dir.path().join("data.enc").exists());
}

#[test]
fn invalid_source_returns_failure() {
    let dir = tempdir().unwrap();
    cargo_bin_cmd!("rsecure")
        .args([
            "decrypt",
            "-s",
            dir.path().join("missing").to_str().unwrap(),
        ])
        .assert()
        .failure();
}

#[test]
fn excessive_argon2_header_is_rejected_before_derivation() {
    let dir = tempdir().unwrap();
    let encrypted = dir.path().join("hostile.enc");
    let mut header = vec![0u8; 67];
    header[..4].copy_from_slice(b"RSEC");
    header[4] = 3;
    header[5] = 1;
    header[6..10].copy_from_slice(&131_072u32.to_le_bytes());
    header[42..46].copy_from_slice(&262_145u32.to_le_bytes());
    header[46..50].copy_from_slice(&1u32.to_le_bytes());
    header[50] = 1;
    fs::write(&encrypted, header).unwrap();
    cargo_bin_cmd!("rsecure")
        .args(["decrypt", "-s", encrypted.to_str().unwrap()])
        .write_stdin("password\n")
        .assert()
        .failure()
        .stderr(predicates::str::contains(
            "Argon2 parameters exceed safety limits",
        ));
    assert!(!dir.path().join("hostile").exists());
}

#[test]
fn trusted_high_cost_file_requires_explicit_override() {
    let dir = tempdir().unwrap();
    let source = dir.path().join("data");
    let encrypted = dir.path().join("data.enc");
    fs::write(&source, b"secret").unwrap();
    cargo_bin_cmd!("rsecure")
        .args([
            "encrypt",
            "--passphrase",
            "--argon2-memory",
            "8",
            "--argon2-time",
            "11",
            "-r",
            "-s",
            source.to_str().unwrap(),
        ])
        .write_stdin("password\npassword\n")
        .assert()
        .success();
    cargo_bin_cmd!("rsecure")
        .args(["decrypt", "-s", encrypted.to_str().unwrap()])
        .write_stdin("password\n")
        .assert()
        .failure();
    cargo_bin_cmd!("rsecure")
        .args([
            "decrypt",
            "--allow-expensive-kdf",
            "-s",
            encrypted.to_str().unwrap(),
        ])
        .write_stdin("password\n")
        .assert()
        .success();
    assert_eq!(fs::read(source).unwrap(), b"secret");
}

#[test]
fn directory_decryption_returns_failure_on_corrupt_file() {
    let dir = tempdir().unwrap();
    let key = dir.path().join("key");
    fs::write(&key, [7u8; 32]).unwrap();
    fs::write(dir.path().join("bad.enc"), b"broken file").unwrap();
    cargo_bin_cmd!("rsecure")
        .args([
            "decrypt",
            "-p",
            key.to_str().unwrap(),
            "-s",
            dir.path().to_str().unwrap(),
        ])
        .assert()
        .failure()
        .stdout(predicates::str::contains("1 failed"));
}

#[test]
fn old_predictable_temporary_paths_are_untouched() {
    let dir = tempdir().unwrap();
    let key = dir.path().join("key");
    let source = dir.path().join("data");
    let old_temp = dir.path().join("data.enc.tmp");
    fs::write(&key, [7u8; 32]).unwrap();
    fs::write(&source, b"source").unwrap();
    fs::write(&old_temp, b"unrelated").unwrap();
    cargo_bin_cmd!("rsecure")
        .args([
            "encrypt",
            "-p",
            key.to_str().unwrap(),
            "-s",
            source.to_str().unwrap(),
        ])
        .assert()
        .success();
    assert_eq!(fs::read(old_temp).unwrap(), b"unrelated");
}
