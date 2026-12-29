//! Derived registry module (`@runtime/registry.json`).

pub mod builder;

pub use builder::{
    build_registry, build_registry_with_timestamp, load_registry, registry_path, write_registry,
    DerivedRegistry, NetworkMembership, RegistryDatabase, RegistryExtension, RegistryMailServer,
    RegistryService, RegistryStatic,
};
