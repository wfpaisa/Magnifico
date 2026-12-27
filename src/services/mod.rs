pub mod app_leftovers;
pub mod app_uninstall;
mod big_items;
pub mod clean_sources;
mod cleaner;
pub mod cleanup_trash;
pub mod disk_scope;
mod file_finder;
pub mod held_space;
mod icon_resolver;
mod kernel_cleanup;
mod log_cleanup;
mod open_files;
mod plan_builder;
mod projects;
pub mod removal_update;
pub mod review_items;
pub mod scan_cache;
pub mod scan_jobs;
mod scanner;
mod secure_delete;
mod security;
pub mod simulation;
mod storage_analyzer;
pub mod system_preview;
pub mod trash_store;

pub use cleaner::{trash_entries, CleanOptions, CleanProgress, Cleaner, TRASH_MAX_FILES};
#[cfg(test)]
pub use file_finder::{find_duplicates, find_large_files};
pub use file_finder::{scan_large, DuplicateProgress, FileKind, FoundFile};
pub use icon_resolver::{DesktopEnvironment, DisplayServer, IconDiagnostics, IconResolver};
pub use kernel_cleanup::{build_plan, removal_command};
pub use log_cleanup::{system_journal_available, vacuum_system_journal};
pub use plan_builder::{build_cleanup_plan, PlanInputs};
pub use scanner::{ScanOptions, Scanner};
pub use secure_delete::storage_facts;
pub use security::SecurityAuditor;
pub use storage_analyzer::{
    analyze_storage, remove_with_progress, StorageAnalysis, StorageAnalysisError, StorageNode,
    StorageNodeKind, StorageScanOptions, TrashResult, TrashTarget,
};
