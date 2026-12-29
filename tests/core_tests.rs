//! Unit tests for core primitives (Phase 0 Verification Gate)

use hostctl::core::config::*;
use hostctl::core::errors::*;
use hostctl::core::fs::*;
use hostctl::core::lock::*;
use std::fs;
use std::path::Path;
use tempfile::TempDir;

#[cfg(test)]
mod config_tests {
    use super::*;

    #[test]
    fn test_resolve_hostctl_root_cli_priority() {
        let temp = TempDir::new().unwrap();
        let cli_path = temp.path().join("cli-root");

        let root = resolve_hostctl_root(Some(&cli_path)).unwrap();
        assert_eq!(root, cli_path);
    }

    #[test]
    fn test_default_host_config_validation() {
        let config = HostConfig::default();
        assert!(config.validate().is_ok());
    }

    #[test]
    fn test_host_config_invalid_email() {
        let mut config = HostConfig::default();
        config.acme_email = "not-an-email".to_string();
        assert!(config.validate().is_err());
    }

    #[test]
    fn test_host_config_retention_bounds() {
        let mut config = HostConfig::default();

        config.release_retention = 0;
        assert!(config.validate().is_err());

        config.release_retention = 51;
        assert!(config.validate().is_err());

        config.release_retention = 25;
        assert!(config.validate().is_ok());
    }

    #[test]
    fn test_host_config_memory_limit_format() {
        let mut config = HostConfig::default();

        config.caddy_memory_limit = "invalid".to_string();
        assert!(config.validate().is_err());

        config.caddy_memory_limit = "64m".to_string();
        assert!(config.validate().is_ok());

        config.caddy_memory_limit = "1g".to_string();
        assert!(config.validate().is_ok());
    }

    #[test]
    fn test_ui_config_listen_validation() {
        let mut ui = UiConfig::default();

        ui.listen = "0.0.0.0:9090".to_string();
        assert!(ui.validate().is_err());

        ui.listen = "127.0.0.1:9090".to_string();
        assert!(ui.validate().is_ok());

        ui.listen = "127.0.0.1:65535".to_string();
        assert!(ui.validate().is_ok());

        ui.listen = "127.0.0.1:0".to_string();
        assert!(ui.validate().is_err());
    }

    #[test]
    fn test_ui_config_public_exposure() {
        let mut ui = UiConfig::default();

        ui.public_exposure.enabled = true;
        ui.public_exposure.domain = None;
        assert!(ui.validate().is_err());

        ui.public_exposure.domain = Some("panel.example.com".to_string());
        assert!(ui.validate().is_ok());

        ui.public_exposure.domain = Some("invalid".to_string());
        assert!(ui.validate().is_err());
    }

    #[test]
    fn test_validate_name() {
        assert!(validate_name("myapp").is_ok());
        assert!(validate_name("my-app-123").is_ok());
        assert!(validate_name("a").is_ok());

        // Uppercase
        assert!(validate_name("MyApp").is_err());
        // Starts with number
        assert!(validate_name("123app").is_err());
        // Underscore
        assert!(validate_name("my_app").is_err());
        // Too long
        assert!(validate_name(&"a".repeat(41)).is_err());
        // Reserved
        assert!(validate_name("caddy").is_err());
        assert!(validate_name("hostctl").is_err());
        assert!(validate_name("hostctl-ui").is_err());
        assert!(validate_name("localhost").is_err());
        assert!(validate_name("all").is_err());
    }

    #[test]
    fn test_load_save_host_config() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();

        fs::create_dir_all(root.join("@config")).unwrap();

        let config = HostConfig::with_email("test@example.com".to_string());
        save_host_config(root, &config).unwrap();

        let loaded = load_host_config(root).unwrap();
        assert_eq!(loaded.acme_email, "test@example.com");
        assert_eq!(loaded.schema_version, 1);
        assert_eq!(loaded.release_retention, 5);
    }

    #[test]
    fn test_static_app_manifest_validation() {
        let manifest = StaticAppManifest {
            base: AppConfig {
                schema_version: 1,
                name: "app".to_string(),
                app_type: AppType::Static,
                enabled: true,
            },
            domains: vec!["app.example.com".to_string()],
            www_redirect: WwwRedirect::None,
            root: ".".to_string(),
            index: "index.html".to_string(),
            spa: true,
            compression: true,
            headers: std::collections::HashMap::new(),
            subpaths: vec![],
        };

        assert!(manifest.validate(&[]).is_ok());

        // No domains
        let mut m = manifest.clone();
        m.domains = vec![];
        assert!(m.validate(&[]).is_err());

        // Invalid domain
        let mut m = manifest.clone();
        m.domains = vec!["not-a-domain".to_string()];
        assert!(m.validate(&[]).is_err());

        // Subpath references unknown service
        let mut m = manifest.clone();
        m.subpaths = vec![SubpathConfig {
            path: "/api/*".to_string(),
            service: "unknown".to_string(),
            strip_prefix: false,
            websocket: true,
        }];
        assert!(m.validate(&[]).is_err());
    }

    #[test]
    fn test_web_service_manifest_validation() {
        let manifest = WebServiceManifest {
            base: AppConfig {
                schema_version: 1,
                name: "api".to_string(),
                app_type: AppType::Service,
                enabled: true,
            },
            domains: vec!["api.example.com".to_string()],
            image: "ghcr.io/user/api:latest".to_string(),
            internal_port: 3000,
            protocol: "http".to_string(),
            websocket: true,
            compression: true,
            headers: std::collections::HashMap::new(),
            networks: vec![
                NetworkAttachment { name: "public-web".to_string(), alias: Some("api".to_string()) },
                NetworkAttachment { name: "database".to_string(), alias: None },
            ],
            database: Some(DatabaseConfig {
                engine: DatabaseEngine::Postgres,
                name: "api_db".to_string(),
            }),
            health: Some(HealthConfig {
                path: "/health".to_string(),
                interval_secs: 30,
                timeout_secs: 5,
                startup_timeout_secs: 90,
            }),
            resources: Some(ResourceLimits {
                memory: "192m".to_string(),
                cpus: 0.5,
            }),
            publish_host_port: false,
            publish_bind: "127.0.0.1".to_string(),
            env_file: "deployment.env".to_string(),
        };

        let networks = vec![
            "public-web".to_string(),
            "database".to_string(),
            "internal".to_string(),
        ];
        let db_engines = vec![DatabaseEngine::Postgres];

        assert!(manifest.validate(&networks, &db_engines).is_ok());

        // Unknown network
        let mut m = manifest.clone();
        m.networks.push(NetworkAttachment { name: "unknown".to_string(), alias: None });
        assert!(m.validate(&networks, &db_engines).is_err());

        // Invalid port
        let mut m = manifest.clone();
        m.internal_port = 0;
        assert!(m.validate(&networks, &db_engines).is_err());

        // Invalid protocol
        let mut m = manifest.clone();
        m.protocol = "tcp".to_string();
        assert!(m.validate(&networks, &db_engines).is_err());
    }

    #[test]
    fn test_database_engine_manifest_validation() {
        let manifest = DatabaseEngineManifest {
            base: AppConfig {
                schema_version: 1,
                name: "postgres".to_string(),
                app_type: AppType::Database,
                enabled: true,
            },
            engine: DatabaseEngine::Postgres,
            version: "17".to_string(),
            image: "docker.io/library/postgres:17-alpine".to_string(),
            port: 5432,
            network: "database".to_string(),
            storage: StorageConfig {
                driver: StorageDriver::Bind,
                host_path: "@data/postgres".to_string(),
                mount: "/var/lib/postgresql/data".to_string(),
            },
            resources: Some(ResourceLimits {
                memory: "256m".to_string(),
                cpus: 0.4,
            }),
            settings: DatabaseSettings::default(),
            backup: BackupConfig::default(),
        };

        let networks = vec!["database".to_string(), "internal".to_string()];
        assert!(manifest.validate(&networks).is_ok());

        // Unknown network
        let mut m = manifest.clone();
        m.network = "unknown".to_string();
        assert!(m.validate(&networks).is_err());
    }
}

#[cfg(test)]
mod fs_tests {
    use super::*;

    #[test]
    fn test_validate_path_within_root() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();

        // Create a valid subdirectory
        let subdir = root.join("subdir");
        fs::create_dir_all(&subdir).unwrap();
        let valid_file = subdir.join("file.txt");
        fs::write(&valid_file, b"test").unwrap();

        // Valid path within root
        assert!(validate_path_within_root(root, &valid_file).is_ok());

        // Path outside root (different temp dir)
        let outside = TempDir::new().unwrap();
        assert!(validate_path_within_root(root, outside.path()).is_err());
    }

    #[test]
    fn test_validate_relative_path() {
        assert!(validate_relative_path(Path::new("subdir/file.txt")).is_ok());
        assert!(validate_relative_path(Path::new("subdir/nested/file.txt")).is_ok());

        // Parent directory traversal
        assert!(validate_relative_path(Path::new("../etc/passwd")).is_err());
        assert!(validate_relative_path(Path::new("subdir/../../etc")).is_err());

        // Absolute path
        assert!(validate_relative_path(Path::new("/absolute")).is_err());
        assert!(validate_relative_path(Path::new("/etc/passwd")).is_err());
    }

    #[test]
    fn test_safe_join() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();

        // Valid relative path (safe_join returns the canonicalized path).
        let joined = safe_join(root, Path::new("subdir/file.txt")).unwrap();
        let expected = fs::canonicalize(root)
            .unwrap()
            .join("subdir")
            .join("file.txt");
        assert_eq!(joined, expected);

        // Traversal attempt
        assert!(safe_join(root, Path::new("../etc/passwd")).is_err());

        // Absolute path
        assert!(safe_join(root, Path::new("/absolute")).is_err());
    }

    #[test]
    fn test_write_atomic() {
        let temp = TempDir::new().unwrap();
        let file = temp.path().join("test.txt");

        // Write initial content
        write_atomic(&file, b"hello world").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"hello world");

        // Overwrite atomically
        write_atomic(&file, b"new content").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"new content");
    }

    #[test]
    fn test_write_secret_permissions() {
        let temp = TempDir::new().unwrap();
        let file = temp.path().join("secret.env");

        write_secret(&file, b"SECRET=value").unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let perms = fs::metadata(&file).unwrap().permissions();
            assert_eq!(perms.mode() & 0o777, SECRET_FILE_MODE);
        }
    }

    #[test]
    fn test_atomic_symlink() {
        let temp = TempDir::new().unwrap();
        let target = temp.path().join("target.txt");
        let link = temp.path().join("current");

        fs::write(&target, b"target content").unwrap();
        atomic_symlink(&target, &link).unwrap();

        assert!(link.exists());
        #[cfg(unix)]
        assert_eq!(fs::read_link(&link).unwrap(), target);
        assert_eq!(fs::read(&link).unwrap(), b"target content");
    }

    #[test]
    fn test_ensure_dir() {
        let temp = TempDir::new().unwrap();
        let dir = temp.path().join("nested/deep/dir");

        ensure_dir(&dir, DEFAULT_DIR_MODE).unwrap();
        assert!(dir.is_dir());

        // Idempotent
        ensure_dir(&dir, DEFAULT_DIR_MODE).unwrap();
    }

    #[test]
    fn test_ensure_secret_dir() {
        let temp = TempDir::new().unwrap();
        let dir = temp.path().join("secret");

        ensure_secret_dir(&dir).unwrap();
        assert!(dir.is_dir());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let perms = fs::metadata(&dir).unwrap().permissions();
            assert_eq!(perms.mode() & 0o777, SECRET_DIR_MODE);
        }
    }

    #[test]
    fn test_read_file_string() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();
        let file = root.join("test.txt");

        fs::write(&file, "hello world").unwrap();
        let content = read_file_string(root, Path::new("test.txt")).unwrap();
        assert_eq!(content, "hello world");
    }
}

#[cfg(test)]
mod lock_tests {
    use super::*;
    use std::thread;
    use std::time::Duration;

    #[test]
    fn test_acquire_exclusive_lock() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();

        let guard = acquire_exclusive_lock(root, DEFAULT_LOCK_TIMEOUT_SECS).unwrap();
        assert_eq!(guard.lock_type(), LockType::Exclusive);
        drop(guard); // Release
    }

    #[test]
    fn test_acquire_shared_lock() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();

        let guard = acquire_shared_lock(root, DEFAULT_LOCK_TIMEOUT_SECS).unwrap();
        assert_eq!(guard.lock_type(), LockType::Shared);
        drop(guard);
    }

    #[test]
    fn test_exclusive_blocks_exclusive() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();

        // Acquire first exclusive lock
        let _guard1 = acquire_exclusive_lock(root, DEFAULT_LOCK_TIMEOUT_SECS).unwrap();

        // Try to acquire second exclusive lock with short timeout - should fail
        let result = acquire_exclusive_lock(root, 1);
        assert!(result.is_err());
        assert_eq!(result.unwrap_err().exit_code(), 4); // LockContention = exit code 4
    }

    #[test]
    fn test_shared_allows_shared() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();

        // Acquire first shared lock
        let _guard1 = acquire_shared_lock(root, DEFAULT_LOCK_TIMEOUT_SECS).unwrap();

        // Second shared lock should succeed
        let guard2 = acquire_shared_lock(root, DEFAULT_LOCK_TIMEOUT_SECS).unwrap();
        assert_eq!(guard2.lock_type(), LockType::Shared);
        drop(guard2);
    }

    #[test]
    fn test_exclusive_blocks_shared() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();

        // Acquire exclusive lock
        let _guard1 = acquire_exclusive_lock(root, DEFAULT_LOCK_TIMEOUT_SECS).unwrap();

        // Shared lock should fail
        let result = acquire_shared_lock(root, 1);
        assert!(result.is_err());
    }

    #[test]
    fn test_shared_blocks_exclusive() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();

        // Acquire shared lock
        let _guard1 = acquire_shared_lock(root, DEFAULT_LOCK_TIMEOUT_SECS).unwrap();

        // Exclusive lock should fail
        let result = acquire_exclusive_lock(root, 1);
        assert!(result.is_err());
    }

    #[test]
    fn test_lock_release_on_drop() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();

        {
            let _guard = acquire_exclusive_lock(root, DEFAULT_LOCK_TIMEOUT_SECS).unwrap();
        } // Lock released here

        // Should be able to acquire again
        let guard2 = acquire_exclusive_lock(root, DEFAULT_LOCK_TIMEOUT_SECS).unwrap();
        drop(guard2);
    }

    #[test]
    fn test_try_acquire_lock() {
        let temp = TempDir::new().unwrap();
        let root = temp.path();

        // First acquire should succeed
        let guard = try_acquire_lock(root, LockType::Exclusive).unwrap();
        assert!(guard.is_some());
        drop(guard.unwrap());

        // Second should succeed (after release)
        let guard = try_acquire_lock(root, LockType::Exclusive).unwrap();
        assert!(guard.is_some());
    }

    #[test]
    fn test_lock_manager() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().to_path_buf();

        let manager = LockManager::new(root, DEFAULT_LOCK_TIMEOUT_SECS);

        let guard = manager.exclusive().unwrap();
        drop(guard);
        let _guard = manager.shared().unwrap(); // After exclusive is dropped
    }

    #[test]
    fn test_concurrent_lock_access() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().to_path_buf();
        let (tx, rx) = std::sync::mpsc::channel();

        // Spawn a thread that holds an exclusive lock longer than the caller's
        // 1s timeout, and signal once the lock is actually held.
        let root_clone = root.clone();
        let handle = thread::spawn(move || {
            let _guard = acquire_exclusive_lock(&root_clone, 10).unwrap();
            tx.send(()).unwrap();
            thread::sleep(Duration::from_millis(1200));
            // Lock released on drop
        });

        rx.recv().unwrap();

        // Try to acquire - should fail with timeout
        let result = acquire_exclusive_lock(&root, 1);
        assert!(result.is_err());
        assert_eq!(result.unwrap_err().exit_code(), 4);

        handle.join().unwrap();
    }
}

#[cfg(test)]
mod error_tests {
    use super::*;

    #[test]
    fn test_exit_codes() {
        assert_eq!(HostctlError::GeneralError(anyhow::anyhow!("test")).exit_code(), 1);
        assert_eq!(HostctlError::ValidationError("test".into()).exit_code(), 2);
        assert_eq!(HostctlError::DependencyConflict("test".into()).exit_code(), 3);
        assert_eq!(HostctlError::LockContention("test".into()).exit_code(), 4);
        assert_eq!(HostctlError::DeployRolledBack("test".into()).exit_code(), 5);
        assert_eq!(HostctlError::RollbackFailed("test".into()).exit_code(), 6);
        assert_eq!(HostctlError::CaddyReloadFailed("test".into()).exit_code(), 7);
        assert_eq!(HostctlError::ConfirmationRequired("test".into()).exit_code(), 8);
    }

    #[test]
    fn test_error_constructors() {
        let e = HostctlError::validation("invalid manifest");
        assert_eq!(e.exit_code(), 2);

        let e = HostctlError::lock_contention("timeout");
        assert_eq!(e.exit_code(), 4);

        let e = HostctlError::confirmation_required("drop database");
        assert_eq!(e.exit_code(), 8);

        let e = HostctlError::config_error("bad config");
        assert_eq!(e.exit_code(), 2);
    }
}