//! Linux + rootless Podman integration test for Phase 4 Verification Gate.
//!
//! Exercises the real Postgres 17 engine lifecycle:
//! pull + start `postgres:17-alpine` on an internal network, provision
//! `api_db` + `api_user`, connect from a separate container on the network,
//! run a compressed backup, mutate data, restore with a pre-restore safety
//! snapshot, and verify data integrity and post-restore cleanup.
//!
//! This test is ignored by default because it requires Linux, Podman, and
//! network/image access. Run explicitly with:
//!
//! ```text
//! cargo test --test db_podman_integration -- --ignored --test-threads=1 --nocapture
//! ```

#![cfg(target_os = "linux")]

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use flate2::read::GzDecoder;

use hostctl::core::config::HostConfig;
use hostctl::core::fs::write_secret;
use hostctl::database::backup::{backup_engine, restore_engine};
use hostctl::database::credentials::load_credential;
use hostctl::database::guard::validate_confirmation;
use hostctl::database::provision::{
    create_app_database, drop_app_database, ProvisionOptions,
};
use hostctl::database::runtime::{DatabaseRuntime, RealDatabaseRuntime};
use hostctl::runtime::Runtime;
use hostctl::database::{
    engine_config_dir, save_engine_manifest, DatabaseEngine,
};
use hostctl::database::postgres;

const CONTAINER: &str = "hostctl-db-postgres";

struct Cleanup {
    network: String,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = Command::new("podman")
            .args(["rm", "-f", CONTAINER])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = Command::new("podman")
            .args(["network", "rm", &self.network])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

fn podman(args: &[&str]) -> Output {
    Command::new("podman")
        .args(args)
        .output()
        .expect("failed to spawn podman")
}

fn assert_ok(output: Output, context: &str) {
    assert!(
        output.status.success(),
        "{} failed (exit {:?})\nstdout:\n{}\nstderr:\n{}",
        context,
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn podman_available() -> bool {
    Command::new("podman")
        .arg("version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn container_exists(name: &str) -> bool {
    Command::new("podman")
        .args(["container", "exists", name])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn psql_in_test_container(network: &str, url: &str, sql: &str) -> Output {
    podman(&[
        "run",
        "--rm",
        "--network",
        network,
        postgres::DEFAULT_IMAGE,
        "psql",
        url,
        "-v",
        "ON_ERROR_STOP=1",
        "-t",
        "-A",
        "-c",
        sql,
    ])
}

fn decompress(path: &Path) -> String {
    let file = fs::File::open(path).expect("open compressed backup");
    let mut decoder = GzDecoder::new(file);
    let mut content = String::new();
    decoder
        .read_to_string(&mut content)
        .expect("decompress backup");
    content
}

#[test]
#[ignore = "requires Linux + Podman; run with --ignored --test-threads=1"]
fn postgres_install_create_backup_restore_and_data_integrity() {
    if !podman_available() {
        eprintln!("skipping: podman is not available");
        return;
    }
    if container_exists(CONTAINER) {
        eprintln!(
            "skipping: container '{}' already exists; remove it before running this test",
            CONTAINER
        );
        return;
    }

    let temp = tempfile::TempDir::new().expect("tempdir");
    let root = temp.path().join("host");
    fs::create_dir_all(&root).expect("create host root");

    // 1. Install state: manifest + 0600 superuser env + separate @data/postgres.
    let manifest = postgres::default_manifest();
    assert_eq!(manifest.image, "docker.io/library/postgres:17-alpine");
    assert_eq!(manifest.network, "database");
    save_engine_manifest(&root, &manifest).expect("save engine manifest");
    let env_path = engine_config_dir(&root, DatabaseEngine::Postgres).join("deployment.env");
    let superuser_password = "integration-superuser-password";
    write_secret(
        &env_path,
        postgres::render_env_file(superuser_password).as_bytes(),
    )
    .expect("write superuser env");
    let data_dir = root.join("@data/postgres");
    fs::create_dir_all(&data_dir).expect("create data dir");

    // Unique internal network named as the engine would use in production.
    let network = format!("hostctl-it-db-{}", std::process::id());
    assert_ok(
        podman(&["network", "create", "--internal", &network]),
        "podman network create --internal",
    );
    let _cleanup = Cleanup {
        network: network.clone(),
    };

    let runtime = RealDatabaseRuntime::new(Runtime::podman());
    runtime
        .pull_image(&manifest.image)
        .expect("pull postgres:17-alpine");

    // 2. Start Postgres with the manifest's conservative tuning and storage.
    let volume = format!("{}:{}:Z", data_dir.display(), manifest.storage.mount);
    let env_file = env_path.to_string_lossy().into_owned();
    assert_ok(
        podman(&[
            "run",
            "--detach",
            "--name",
            CONTAINER,
            "--network",
            &network,
            "--network-alias",
            "postgres",
            "--env-file",
            &env_file,
            "--volume",
            &volume,
            "--memory",
            "256m",
            "--cpus",
            "0.4",
            &manifest.image,
            "postgres",
            "-c",
            "shared_buffers=96MB",
            "-c",
            "max_connections=20",
            "-c",
            "work_mem=2MB",
            "-c",
            "maintenance_work_mem=32MB",
            "-c",
            "effective_cache_size=256MB",
            "-c",
            "max_wal_size=512MB",
        ]),
        "podman run postgres",
    );

    // Wait for Postgres readiness.
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        let ready = Command::new("podman")
            .args(["exec", CONTAINER, "pg_isready", "-U", "postgres"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ready {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Postgres container did not become ready within 90s"
        );
        thread::sleep(Duration::from_millis(500));
    }

    // 3. Provision api_db + api_user and verify secret handling.
    let service_dir = root.join("@web-services/api");
    fs::create_dir_all(&service_dir).expect("create @web-services/api");
    let provisioned = create_app_database(
        &root,
        "api",
        DatabaseEngine::Postgres,
        &runtime,
        &ProvisionOptions {
            db_name: None,
            write_env: true,
            dry_run: false,
        },
    )
    .expect("provision api database");
    assert_eq!(provisioned.db_name, "api_db");
    assert_eq!(provisioned.username, "api_user");
    assert!(provisioned.url.contains("********"));
    let password = load_credential(&root, "api").expect("load api password");
    assert_eq!(password.len(), 64);
    assert!(!provisioned.url.contains(&password));

    let api_env = service_dir.join("deployment.env");
    let api_env_content = fs::read_to_string(&api_env).expect("read api deployment.env");
    assert!(api_env_content.contains(&format!(
        "DATABASE_URL=postgresql://api_user:{}@postgres:5432/api_db",
        password
    )));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&api_env).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(&env_path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    // 4. Verify connection from a separate test container on the internal
    // database network using the least-privilege role.
    let api_url = format!("postgresql://api_user:{}@postgres:5432/api_db", password);
    let create_data = psql_in_test_container(
        &network,
        &api_url,
        "CREATE TABLE items (id serial PRIMARY KEY, value text NOT NULL); \
         INSERT INTO items (value) VALUES ('before-backup'); \
         SELECT count(*) FROM items;",
    );
    assert_ok(create_data, "connect + insert from test container");
    let count_out = psql_in_test_container(&network, &api_url, "SELECT count(*) FROM items;");
    assert_ok(count_out.clone(), "count rows from test container");
    assert_eq!(String::from_utf8_lossy(&count_out.stdout).trim(), "1");

    // 5. Run a compressed backup and verify the dump payload.
    let backup = backup_engine(
        &root,
        &HostConfig::default(),
        &manifest,
        &runtime,
        false,
    )
    .expect("backup postgres");
    let backup_path = PathBuf::from(&backup.file);
    assert!(backup_path.is_file(), "backup file exists");
    assert!(backup.bytes > 0, "backup is non-empty");
    assert!(backup.file.ends_with(".sql.gz"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&backup_path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let dump_sql = decompress(&backup_path);
    assert!(dump_sql.contains("before-backup"));
    assert!(dump_sql.contains("api_db"));

    // 6. Mutate data after backup so restore must bring old data back.
    let mutate = psql_in_test_container(
        &network,
        &api_url,
        "DELETE FROM items; INSERT INTO items (value) VALUES ('after-backup');",
    );
    assert_ok(mutate, "mutate data after backup");
    let after_out =
        psql_in_test_container(&network, &api_url, "SELECT value FROM items ORDER BY id;");
    assert_ok(after_out.clone(), "query mutated data");
    assert_eq!(
        String::from_utf8_lossy(&after_out.stdout).trim(),
        "after-backup"
    );

    // 7. Restore enforces the destructive gate, takes a safety snapshot, then
    // restores the chosen backup.
    let gate = validate_confirmation(false, Some("postgres"), "postgres", "db restore postgres");
    assert_eq!(gate.unwrap_err().exit_code(), 8);
    let restored = restore_engine(
        &root,
        &HostConfig::default(),
        &manifest,
        &runtime,
        &backup_path,
        false,
    )
    .expect("restore postgres");
    let snapshot_path = PathBuf::from(&restored.safety_snapshot);
    assert!(
        snapshot_path.is_file(),
        "pre-restore safety snapshot must exist"
    );
    assert!(restored.safety_snapshot.contains("-pre-restore.sql.gz"));
    assert!(
        decompress(&snapshot_path).contains("after-backup"),
        "safety snapshot should capture pre-restore state"
    );

    let restored_out =
        psql_in_test_container(&network, &api_url, "SELECT value FROM items ORDER BY id;");
    assert_ok(restored_out.clone(), "query restored data");
    assert_eq!(
        String::from_utf8_lossy(&restored_out.stdout).trim(),
        "before-backup",
        "data integrity must be preserved across backup + restore"
    );

    // 8. Drop removes the database + role and metadata (still gated by exit 8).
    let drop_gate = drop_app_database(
        &root,
        "api",
        DatabaseEngine::Postgres,
        false,
        Some("api"),
        &runtime,
        false,
    );
    assert_eq!(drop_gate.unwrap_err().exit_code(), 8);
    let dropped = drop_app_database(
        &root,
        "api",
        DatabaseEngine::Postgres,
        true,
        Some("api"),
        &runtime,
        false,
    )
    .expect("drop api database");
    assert_eq!(dropped.db_name, "api_db");
    let post_drop = psql_in_test_container(&network, &api_url, "SELECT 1;");
    assert!(
        !post_drop.status.success(),
        "dropped role/database must no longer be usable"
    );
}
