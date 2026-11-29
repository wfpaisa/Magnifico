use crate::models::{
    AppRule, BrowserDataType, BrowserRule, BrowserType, CustomRule, DeletionMode, FileEntry,
    ScanResult, SystemRule, SystemRuleType,
};
use crate::services::SecurityAuditor;
use rayon::prelude::*;
use std::collections::HashSet;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use walkdir::WalkDir;

#[derive(Debug, Clone, Copy)]
pub struct ScanOptions {
    pub log_retention_days: u32,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            log_retention_days: 30,
        }
    }
}

pub struct Scanner {
    security: SecurityAuditor,
    log_retention_days: u32,
    cancelled: Arc<AtomicBool>,
}

impl Scanner {
    pub fn new() -> Self {
        Self::with_options(ScanOptions::default())
    }

    pub fn with_options(options: ScanOptions) -> Self {
        Self::with_options_and_cancellation(options, Arc::new(AtomicBool::new(false)))
    }

    pub fn with_options_and_cancellation(options: ScanOptions, cancelled: Arc<AtomicBool>) -> Self {
        let security = SecurityAuditor::new();
        // Following directory symlinks allows a lexical cleanup path to escape
        // its scanned root. This unsafe mode is intentionally disabled even
        // when loading an older configuration that requested it.
        Self {
            security,
            log_retention_days: options.log_retention_days.max(1),
            cancelled,
        }
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    /// The flag that stops this scan, for helpers that walk on their own.
    pub(crate) fn cancellation(&self) -> &AtomicBool {
        &self.cancelled
    }

    pub fn scan_browser_rules(&self, rules: &[BrowserRule]) -> ScanResult {
        // Pre-compute which browsers are currently running to prevent
        // cleaning SQLite databases (History, Cookies) while in use.
        // `running_browsers()` walks /proc exactly once; calling
        // `is_running()` per browser would walk it nine times.
        let running_browsers: HashSet<BrowserType> = BrowserType::running_browsers();
        let installed_browsers: HashSet<BrowserType> = BrowserType::all()
            .iter()
            .copied()
            .filter(BrowserType::is_installed)
            .collect();

        let results: Vec<ScanResult> = rules
            .par_iter()
            .filter(|r| r.enabled)
            .map(|rule| {
                let mut result = ScanResult::new();

                if self.is_cancelled() {
                    result.cancelled = true;
                    return result;
                }

                let candidates = rule.effective_paths();
                let Some(primary) = candidates.first().cloned() else {
                    result.add_error(format!("No path for browser rule: {}", rule.display_name()));
                    return result;
                };

                if rule.custom_path.is_none() && !installed_browsers.contains(&rule.browser) {
                    result.add_skipped(
                        primary,
                        format!("{} is not installed", rule.browser.display_name()),
                    );
                    return result;
                }

                // The cleaner skips every file of a running browser, so the
                // scan must too, or it reports space that cleanup won't free.
                if running_browsers.contains(&rule.browser) {
                    result.add_skipped(
                        primary,
                        format!(
                            "{} is currently running \u{2014} close it before cleaning {} to avoid data corruption",
                            rule.browser.display_name(),
                            rule.data_type.display_name()
                        ),
                    );
                    return result;
                }

                if let Some(reason) = Self::unsupported_browser_cleanup_reason(rule.browser, rule.data_type) {
                    result.add_skipped(PathBuf::from(rule.display_name()), reason);
                    return result;
                }

                for root in Self::browser_scan_roots(candidates) {
                    for relative_path in rule.data_type.relative_paths(rule.browser) {
                        let pattern = root.join(relative_path);
                        result.merge(
                            self.scan_browser_pattern(
                                &pattern,
                                rule.data_type.recurse_directories(),
                            ),
                        );
                    }
                }
                result
            })
            .collect();

        let mut result = ScanResult::new();
        let mut seen_files = HashSet::new();
        let mut seen_dirs = HashSet::new();
        for mut r in results {
            for file in r.files.drain(..) {
                if seen_files.insert(file.path.clone()) {
                    result.add_file(file);
                }
            }
            for dir in r.directories.drain(..) {
                if seen_dirs.insert(dir.path.clone()) {
                    result.add_directory(dir);
                }
            }
            result.skipped.extend(r.skipped);
            result.security_violations.extend(r.security_violations);
            result.errors.extend(r.errors);
            result.cancelled |= r.cancelled;
        }
        result.cancelled |= self.is_cancelled();
        result
    }

    /// Pick which browser roots to scan. Only roots that exist are scanned,
    /// so a native install does not report missing Flatpak or Snap folders.
    /// When none exist, the first (native or custom) root is kept so the
    /// result still explains that the path does not exist.
    fn browser_scan_roots(candidates: Vec<PathBuf>) -> Vec<PathBuf> {
        let existing: Vec<PathBuf> = candidates
            .iter()
            .filter(|root| root.is_dir())
            .cloned()
            .collect();
        if existing.is_empty() {
            candidates.into_iter().take(1).collect()
        } else {
            existing
        }
    }

    fn unsupported_browser_cleanup_reason(
        browser: BrowserType,
        data_type: BrowserDataType,
    ) -> Option<&'static str> {
        match (browser, data_type) {
            (BrowserType::Firefox, BrowserDataType::History | BrowserDataType::DownloadHistory) => {
                Some(
                    "Firefox stores history, downloads, and bookmarks in places.sqlite; whole-file deletion is disabled until SQLite-level cleanup is implemented",
                )
            }
            (
                BrowserType::Chrome
                | BrowserType::Chromium
                | BrowserType::Brave
                | BrowserType::Edge
                | BrowserType::Opera
                | BrowserType::Vivaldi
                | BrowserType::Yandex
                | BrowserType::DuckDuckGo,
                BrowserDataType::DownloadHistory,
            ) => Some(
                "Chromium-based browsers store download history inside the History database; download-only cleanup is disabled until SQLite-level cleanup is implemented",
            ),
            _ => None,
        }
    }

    pub fn scan_app_rules(&self, rules: &[AppRule]) -> ScanResult {
        let results: Vec<ScanResult> = rules
            .par_iter()
            .filter(|r| r.enabled)
            .map(|rule| {
                let mut result = ScanResult::new();

                if self.is_cancelled() {
                    result.cancelled = true;
                    return result;
                }

                let Some(path) = rule.expanded_path() else {
                    result.add_error(format!("Cannot expand path for rule: {}", rule.name));
                    return result;
                };

                if rule.path.to_string_lossy().contains('*') {
                    result.merge(self.scan_glob_pattern(&rule.path));
                } else {
                    result.merge(self.scan_directory(&path, false));
                }
                result
            })
            .collect();

        let mut result = ScanResult::new();
        for r in results {
            result.merge(r);
        }
        result.cancelled |= self.is_cancelled();
        result
    }

    /// Build and dependency folders of projects under `search_roots` that
    /// nobody has changed for `min_age_days`. Projects a running program is
    /// working in are left alone.
    pub fn scan_inactive_projects(
        &self,
        search_roots: &[PathBuf],
        min_age_days: u32,
    ) -> ScanResult {
        let busy = super::open_files::busy_paths();
        let projects = super::projects::find_inactive_projects(
            search_roots,
            std::time::Duration::from_secs(u64::from(min_age_days) * 24 * 60 * 60),
            std::time::SystemTime::now(),
            &busy,
            &self.cancelled,
        );
        let results: Vec<ScanResult> = projects
            .par_iter()
            .flat_map(|project| project.artifacts.par_iter())
            .map(|artifact| self.scan_subfolder_match(artifact, true, None, 0))
            .collect();

        let mut result = ScanResult::new();
        for r in results {
            result.merge(r);
        }
        result.cancelled |= self.is_cancelled();
        result
    }

    /// Size whole folders and single files picked outside the rules
    /// (project build folders, games, models). Folders are removed with
    /// their contents.
    pub fn scan_paths(&self, paths: &[PathBuf]) -> ScanResult {
        let mut result = ScanResult::new();
        for path in paths {
            if self.is_cancelled() {
                result.cancelled = true;
                break;
            }
            let Ok(meta) = std::fs::symlink_metadata(path) else {
                continue;
            };
            if meta.is_dir() {
                result.merge(self.scan_subfolder_match(path, true, None, 0));
            } else if meta.is_file() {
                let audit = self.security.audit_for_deletion(path);
                if audit.is_safe {
                    result.add_file(FileEntry::new(path.clone(), meta.len(), false, false));
                } else {
                    for violation in audit.violations {
                        result.add_skipped(path.clone(), violation.to_string());
                    }
                }
            }
        }
        result
    }

    pub fn scan_custom_rules(&self, rules: &[CustomRule]) -> ScanResult {
        let results: Vec<ScanResult> = rules
            .par_iter()
            .filter(|r| r.enabled)
            .map(|rule| {
                let mut result = ScanResult::new();

                if self.is_cancelled() {
                    result.cancelled = true;
                    return result;
                }

                let Some(path) = rule.expanded_path() else {
                    result.add_error(format!("Cannot expand path for rule: {}", rule.name));
                    return result;
                };

                let include_dirs = matches!(rule.deletion_mode, DeletionMode::FilesAndDirectories);

                if rule.is_subfolder_search() {
                    let name = rule
                        .subfolder_name
                        .as_deref()
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    result.merge(self.scan_subfolder_search(
                        &path,
                        &name,
                        include_dirs,
                        rule.file_pattern.as_deref(),
                        rule.min_age_days,
                        rule.cargo_only,
                    ));
                } else {
                    result.merge(self.scan_directory_with_options(
                        &path,
                        include_dirs,
                        rule.file_pattern.as_deref(),
                        rule.min_age_days,
                    ));
                }
                result
            })
            .collect();

        let mut result = ScanResult::new();
        for r in results {
            result.merge(r);
        }
        result.cancelled |= self.is_cancelled();
        result
    }

    /// Scan a rule that searches `root` for subdirectories whose path
    /// matches the pattern `name` (a single folder name such as `"target"`
    /// or a relative path such as `"target/debug"`) and treats every match
    /// as a cleanup target. With
    /// `DeletionMode::FilesAndDirectories` each matched folder itself is
    /// deleted (contents first); with `FilesOnly` only the files inside
    /// matches are removed and the folder structure is kept.
    fn scan_subfolder_search(
        &self,
        root: &Path,
        name: &str,
        include_dirs: bool,
        file_pattern: Option<&str>,
        min_age_days: u32,
        cargo_only: bool,
    ) -> ScanResult {
        let mut result = ScanResult::new();

        let root_audit = self.security.audit(root);
        if !root_audit.is_safe {
            for violation in root_audit.violations {
                result.add_security_violation(violation.to_string());
            }
            return result;
        }

        if !root.exists() {
            result.add_skipped(root.to_path_buf(), "Path does not exist");
            return result;
        }

        let Some(segments) = Self::parse_subfolder_pattern(name) else {
            result.add_error(format!("Invalid subfolder search pattern '{}'", name));
            return result;
        };

        let matches = self.find_subdirectories_with_segments(root, &segments, cargo_only);
        if matches.is_empty() {
            let kind = if cargo_only { "Cargo build " } else { "" };
            result.add_skipped(
                root.to_path_buf(),
                format!("No {}subdirectories matching '{}' found", kind, name),
            );
            return result;
        }

        let match_results: Vec<ScanResult> = matches
            .par_iter()
            .map(|match_path| {
                self.scan_subfolder_match(match_path, include_dirs, file_pattern, min_age_days)
            })
            .collect();

        for r in match_results {
            result.merge(r);
        }
        result.cancelled |= self.is_cancelled();
        result
    }

    fn scan_subfolder_match(
        &self,
        match_path: &Path,
        include_dirs: bool,
        file_pattern: Option<&str>,
        min_age_days: u32,
    ) -> ScanResult {
        let mut match_result = ScanResult::new();

        let audit = self.security.audit(match_path);
        if !audit.is_safe {
            for violation in audit.violations {
                match_result.add_skipped(match_path.to_path_buf(), violation.to_string());
            }
            return match_result;
        }

        let (inner, complete) = self.scan_tree(
            match_path,
            include_dirs,
            file_pattern,
            min_age_days,
            include_dirs,
        );
        match_result.merge(inner);

        // In FilesAndDirectories mode the matched folder itself is removed
        // once its contents are gone. The cleaner deletes directories
        // deepest-first, so adding the folder here is enough for the whole
        // tree to disappear.
        if include_dirs && !self.is_cancelled() {
            let entry_audit = self.security.audit_for_deletion(match_path);
            if entry_audit.is_safe {
                let is_symlink = std::fs::symlink_metadata(match_path)
                    .map(|m| m.file_type().is_symlink())
                    .unwrap_or(false);
                match_result.add_directory(FileEntry::new(
                    match_path.to_path_buf(),
                    0,
                    true,
                    is_symlink,
                ));
                // Nothing inside was left out: the folder goes as one unit.
                if complete && !is_symlink {
                    match_result.whole_dirs = vec![match_path.to_path_buf()];
                }
            } else {
                for v in entry_audit.violations {
                    match_result.add_skipped(match_path.to_path_buf(), v.to_string());
                }
            }
        }

        match_result
    }

    /// Parse a subfolder search pattern such as `"target"` or
    /// `"target/debug"` into normalized path segments. Segments are
    /// trimmed and empty ones (from stray slashes or whitespace) are
    /// dropped. Returns `None` for patterns without a usable segment or
    /// that try to traverse (`.` or `..`).
    pub fn parse_subfolder_pattern(pattern: &str) -> Option<Vec<String>> {
        let segments: Vec<String> = pattern
            .split('/')
            .map(str::trim)
            .filter(|segment| !segment.is_empty())
            .map(str::to_string)
            .collect();

        if segments.is_empty()
            || segments
                .iter()
                .any(|segment| segment == "." || segment == "..")
        {
            return None;
        }

        Some(segments)
    }

    /// Find directories whose path below `root` ends with the given
    /// pattern, e.g. pattern `"target/debug"` matches
    /// `root/project-a/target/debug`. The root itself is never considered
    /// a match. Directory symlinks are neither followed nor matched, so
    /// the search cannot escape the tree. Once a directory matches, its
    /// subtree is not descended into again: an outer match already covers
    /// any same-named folders inside it.
    #[cfg(test)]
    pub fn find_matching_subdirectories(&self, root: &Path, pattern: &str) -> Vec<PathBuf> {
        self.find_matching_subdirectories_filtered(root, pattern, false)
    }

    /// Like [`Self::find_matching_subdirectories`], but with `cargo_only`
    /// a match counts only when it is a Cargo build folder (see
    /// [`Self::is_cargo_build_match`]).
    pub fn find_matching_subdirectories_filtered(
        &self,
        root: &Path,
        pattern: &str,
        cargo_only: bool,
    ) -> Vec<PathBuf> {
        let Some(segments) = Self::parse_subfolder_pattern(pattern) else {
            return Vec::new();
        };
        self.find_subdirectories_with_segments(root, &segments, cargo_only)
    }

    /// True when a folder matched by a pattern of `segment_count` segments
    /// is inside a Cargo build folder: the folder where the pattern starts
    /// (`target` for both "target" and "target/debug") must hold the
    /// `CACHEDIR.TAG` file Cargo creates. A same-named folder holding
    /// screenshots, logs or sources has no such tag and is not matched.
    pub fn is_cargo_build_match(path: &Path, segment_count: usize) -> bool {
        let Some(pattern_start) = path.ancestors().nth(segment_count.saturating_sub(1)) else {
            return false;
        };
        let tag = pattern_start.join("CACHEDIR.TAG");
        // A symlinked tag could point anywhere; only trust a regular file.
        let is_regular_file = std::fs::symlink_metadata(&tag)
            .map(|m| m.file_type().is_file())
            .unwrap_or(false);
        if !is_regular_file {
            return false;
        }
        std::fs::read_to_string(&tag)
            .map(|text| {
                text.starts_with("Signature: 8a477f597d28d172789f06886806bc55")
                    && text.contains("created by cargo")
            })
            .unwrap_or(false)
    }

    fn find_subdirectories_with_segments(
        &self,
        root: &Path,
        segments: &[String],
        cargo_only: bool,
    ) -> Vec<PathBuf> {
        let mut matches = Vec::new();

        let mut walker = WalkDir::new(root)
            .follow_links(false)
            .min_depth(segments.len())
            .into_iter();

        while let Some(entry) = walker.next() {
            if self.is_cancelled() {
                break;
            }
            let Ok(entry) = entry else {
                continue;
            };
            if !entry.file_type().is_dir() {
                continue;
            }
            if !Self::directory_matches_pattern(entry.path(), root, segments) {
                continue;
            }
            // Keep descending into a same-named folder that is not a Cargo
            // build folder: a real one may still sit below it.
            if cargo_only && !Self::is_cargo_build_match(entry.path(), segments.len()) {
                continue;
            }
            matches.push(entry.path().to_path_buf());
            walker.skip_current_dir();
        }

        matches
    }

    fn directory_matches_pattern(path: &Path, root: &Path, segments: &[String]) -> bool {
        let Ok(relative) = path.strip_prefix(root) else {
            return false;
        };

        let components: Vec<&std::ffi::OsStr> = relative
            .components()
            .map(|component| component.as_os_str())
            .collect();

        if components.len() < segments.len() {
            return false;
        }

        components[components.len() - segments.len()..]
            .iter()
            .zip(segments.iter())
            .all(|(component, segment)| *component == std::ffi::OsStr::new(segment.as_str()))
    }

    pub fn scan_system_rules(&self, rules: &[SystemRule]) -> ScanResult {
        let results: Vec<ScanResult> = rules
            .par_iter()
            .filter(|r| r.enabled)
            .map(|rule| {
                let mut result = ScanResult::new();

                if self.is_cancelled() {
                    result.cancelled = true;
                    return result;
                }

                if rule.requires_root() {
                    result.add_skipped(
                        PathBuf::from(rule.display_name()),
                        "Requires root privileges \u{2014} use the System page to run with administrator access",
                    );
                    return result;
                }

                // Files in /tmp touched within the last day are likely still
                // in use by a running program.
                let min_age_days = u32::from(rule.rule_type == SystemRuleType::TmpDirectory);
                for path in rule.effective_paths() {
                    if self.is_cancelled() {
                        result.cancelled = true;
                        break;
                    }
                    result.merge(self.scan_tree(&path, false, None, min_age_days, true).0);
                }
                result
            })
            .collect();

        let mut result = ScanResult::new();
        for r in results {
            result.merge(r);
        }
        result.cancelled |= self.is_cancelled();
        result
    }

    /// Scan user-owned application logs without touching `/var/log` or the
    /// active system journal. Only conventional `.log` and rotated
    /// `.log.*` files older than the configured retention period qualify.
    pub fn scan_application_logs(&self) -> ScanResult {
        let mut roots = Vec::new();
        if let Some(state) = dirs::state_dir() {
            roots.push(state);
        }
        if let Some(cache) = dirs::cache_dir() {
            roots.push(cache);
        }
        self.scan_application_log_paths(&roots, self.log_retention_days)
    }

    fn scan_application_log_paths(&self, roots: &[PathBuf], retention_days: u32) -> ScanResult {
        let mut result = ScanResult::new();
        let Some(cutoff) = std::time::SystemTime::now().checked_sub(
            std::time::Duration::from_secs(retention_days.max(1) as u64 * 86_400),
        ) else {
            result.add_error("Could not calculate the application-log retention cutoff");
            return result;
        };

        for root in roots {
            if self.is_cancelled() {
                result.cancelled = true;
                break;
            }
            if !root.exists() {
                continue;
            }

            let root_audit = self.security.audit(root);
            if !root_audit.is_safe {
                for violation in root_audit.violations {
                    result.add_security_violation(violation.to_string());
                }
                continue;
            }

            for entry in WalkDir::new(root)
                .follow_links(false)
                .into_iter()
                .filter_map(Result::ok)
            {
                if self.is_cancelled() {
                    result.cancelled = true;
                    break;
                }

                let path = entry.path();
                if path == root || !entry.file_type().is_file() || entry.file_type().is_symlink() {
                    continue;
                }

                let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if !(name.ends_with(".log") || name.contains(".log.")) {
                    continue;
                }

                let Ok(metadata) = entry.metadata() else {
                    result.add_skipped(path.to_path_buf(), "Cannot read file metadata");
                    continue;
                };
                let modified = match metadata.modified() {
                    Ok(modified) => modified,
                    Err(_) => {
                        result.add_skipped(
                            path.to_path_buf(),
                            "Cannot determine file age; kept for safety",
                        );
                        continue;
                    }
                };
                if modified > cutoff {
                    continue;
                }

                let audit = self.security.audit_for_deletion(path);
                if !audit.is_safe {
                    for violation in audit.violations {
                        result.add_skipped(path.to_path_buf(), violation.to_string());
                    }
                    continue;
                }

                result.add_file(FileEntry::new(
                    path.to_path_buf(),
                    metadata.len(),
                    false,
                    false,
                ));
            }
        }

        result
    }

    /// Built-in cache folders: their subfolders may go as whole units.
    pub fn scan_directory(&self, path: &Path, include_dirs: bool) -> ScanResult {
        self.scan_tree(path, include_dirs, None, 0, true).0
    }

    fn scan_browser_pattern(&self, pattern: &Path, recurse_dirs: bool) -> ScanResult {
        let pattern_str = pattern.to_string_lossy().to_string();

        if !(pattern_str.contains('*') || pattern_str.contains('?') || pattern_str.contains('[')) {
            return self.scan_browser_target(pattern, recurse_dirs);
        }

        let mut result = ScanResult::new();

        match glob::glob(&pattern_str) {
            Ok(paths) => {
                let mut matched = false;
                for entry in paths.filter_map(|p| p.ok()) {
                    if self.is_cancelled() {
                        result.cancelled = true;
                        break;
                    }
                    matched = true;
                    result.merge(self.scan_browser_target(&entry, recurse_dirs));
                }

                if !matched {
                    result.add_skipped(pattern.to_path_buf(), "Path does not exist");
                }
            }
            Err(e) => {
                result.add_error(format!("Invalid browser glob pattern: {}", e));
            }
        }

        result
    }

    fn scan_browser_target(&self, path: &Path, recurse_dirs: bool) -> ScanResult {
        let mut result = ScanResult::new();

        let audit = self.security.audit(path);
        if !audit.is_safe {
            for violation in audit.violations {
                result.add_security_violation(violation.to_string());
            }
            return result;
        }

        if !path.exists() {
            result.add_skipped(path.to_path_buf(), "Path does not exist");
            return result;
        }

        let metadata = match std::fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(e) => {
                result.add_error(format!(
                    "Cannot read metadata for {}: {}",
                    path.display(),
                    e
                ));
                return result;
            }
        };

        let entry_audit = self.security.audit_for_deletion(path);
        if !entry_audit.is_safe {
            for violation in entry_audit.violations {
                result.add_skipped(path.to_path_buf(), violation.to_string());
            }
            return result;
        }

        let is_symlink = metadata.file_type().is_symlink();
        if metadata.is_dir() {
            result.merge(Self::without_extension_storage(
                self.scan_directory(path, recurse_dirs),
            ));
        } else {
            result.add_file(FileEntry::new(
                path.to_path_buf(),
                metadata.len(),
                false,
                is_symlink,
            ));
        }

        result
    }

    /// Browser extensions keep their own data (settings, password vaults,
    /// crypto wallets) beside website storage: Firefox under
    /// `storage/default/moz-extension+++<uuid>`, Chromium browsers under
    /// `IndexedDB/chrome-extension_<id>_0.indexeddb.*`. Website data cleanup
    /// must never reach into it.
    fn is_extension_storage(path: &Path) -> bool {
        path.components().any(|component| {
            let name = component.as_os_str().to_string_lossy();
            name.starts_with("moz-extension+++") || name.starts_with("chrome-extension_")
        })
    }

    fn without_extension_storage(scanned: ScanResult) -> ScanResult {
        let ScanResult {
            files,
            directories,
            skipped,
            security_violations,
            errors,
            cancelled,
            ..
        } = scanned;
        let mut kept = ScanResult::new();
        for file in files
            .into_iter()
            .filter(|entry| !Self::is_extension_storage(&entry.path))
        {
            kept.add_file(file);
        }
        for directory in directories
            .into_iter()
            .filter(|entry| !Self::is_extension_storage(&entry.path))
        {
            kept.add_directory(directory);
        }
        kept.skipped = skipped;
        kept.security_violations = security_violations;
        kept.errors = errors;
        kept.cancelled = cancelled;
        kept
    }

    pub fn scan_directory_with_options(
        &self,
        path: &Path,
        include_dirs: bool,
        file_pattern: Option<&str>,
        min_age_days: u32,
    ) -> ScanResult {
        self.scan_tree(path, include_dirs, file_pattern, min_age_days, include_dirs)
            .0
    }

    /// Walk `path` and collect what the rule takes. With `whole_children`
    /// and no filter, each direct subfolder taken completely is listed in
    /// `whole_dirs`, so the cleaner can remove it as one unit instead of
    /// file by file. The second value is true when nothing under `path`
    /// was left out.
    fn scan_tree(
        &self,
        path: &Path,
        include_dirs: bool,
        file_pattern: Option<&str>,
        min_age_days: u32,
        whole_children: bool,
    ) -> (ScanResult, bool) {
        let mut result = ScanResult::new();
        let unfiltered = file_pattern.is_none() && min_age_days == 0;
        // Paths left out of the result: a folder holding one is not whole.
        let mut kept: Vec<PathBuf> = Vec::new();
        let mut children: Vec<PathBuf> = Vec::new();

        let audit = self.security.audit(path);
        if !audit.is_safe {
            for violation in audit.violations {
                result.add_security_violation(violation.to_string());
            }
            return (result, false);
        }

        if !path.exists() {
            result.add_skipped(path.to_path_buf(), "Path does not exist");
            return (result, false);
        }

        let age_threshold = if min_age_days > 0 {
            std::time::SystemTime::now()
                .checked_sub(std::time::Duration::from_secs(min_age_days as u64 * 86400))
        } else {
            None
        };

        // Below a root that is its own canonical path, entries are audited
        // from the metadata the walk already has. Folders on another device
        // keep the full audit for everything under them.
        let root_dev = (audit.canonical_path == path)
            .then(|| std::fs::symlink_metadata(path).ok().map(|m| m.dev()))
            .flatten();
        let mut foreign: Vec<PathBuf> = Vec::new();

        let walker = WalkDir::new(path).follow_links(false).into_iter();

        for entry in walker {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    // An unreadable folder: whatever it holds was not seen.
                    kept.push(error.path().unwrap_or(path).to_path_buf());
                    continue;
                }
            };
            if self.is_cancelled() {
                result.cancelled = true;
                break;
            }

            let entry_path = entry.path();

            // The root folder itself is never a target, but a root that is a
            // single file (such as ~/.xsession-errors) is.
            if entry_path == path && entry.file_type().is_dir() {
                continue;
            }

            // Sockets, FIFOs and device nodes hold no disk space, and removing
            // them breaks the programs using them (tmux, ssh-agent, ...).
            let file_type = entry.file_type();
            if !(file_type.is_file() || file_type.is_dir() || file_type.is_symlink()) {
                kept.push(entry_path.to_path_buf());
                continue;
            }
            if entry.depth() == 1 && file_type.is_dir() {
                children.push(entry_path.to_path_buf());
            }

            let metadata = match entry.metadata() {
                Ok(m) => m,
                Err(e) => {
                    result.add_error(format!(
                        "Cannot read metadata for {}: {}",
                        entry_path.display(),
                        e
                    ));
                    kept.push(entry_path.to_path_buf());
                    continue;
                }
            };
            let entry_audit = match root_dev {
                Some(dev) if !foreign.iter().any(|f| entry_path.starts_with(f)) => {
                    if metadata.is_dir() && metadata.dev() != dev {
                        foreign.push(entry_path.to_path_buf());
                    }
                    self.security.audit_walked_entry(entry_path, &metadata, dev)
                }
                _ => self.security.audit_for_deletion(entry_path),
            };
            if !entry_audit.is_safe {
                for v in entry_audit.violations {
                    result.add_skipped(entry_path.to_path_buf(), v.to_string());
                }
                kept.push(entry_path.to_path_buf());
                continue;
            }

            if let Some(pattern) = file_pattern {
                if metadata.is_file() {
                    let name = entry_path.file_name().map(|n| n.to_string_lossy());
                    if let Some(name) = name {
                        if !Self::matches_pattern(&name, pattern) {
                            kept.push(entry_path.to_path_buf());
                            continue;
                        }
                    }
                }
            }

            if let Some(threshold) = age_threshold {
                if let Ok(modified) = metadata.modified() {
                    if modified > threshold {
                        kept.push(entry_path.to_path_buf());
                        continue;
                    }
                }
            }

            let is_symlink = file_type.is_symlink();
            let size = if metadata.is_file() {
                metadata.len()
            } else {
                0
            };

            let file_entry = FileEntry::new(
                entry_path.to_path_buf(),
                size,
                metadata.is_dir(),
                is_symlink,
            );

            if metadata.is_dir() {
                if include_dirs {
                    result.add_directory(file_entry);
                }
            } else {
                result.add_file(file_entry);
            }
        }

        let complete = unfiltered && !result.cancelled && kept.is_empty();
        if whole_children && unfiltered && !result.cancelled {
            result.whole_dirs = children
                .into_iter()
                .filter(|child| !kept.iter().any(|path| path.starts_with(child)))
                .collect();
        }
        (result, complete)
    }

    fn scan_glob_pattern(&self, pattern: &Path) -> ScanResult {
        let mut result = ScanResult::new();

        let pattern_str = pattern.to_string_lossy();

        let expanded = if let Some(relative) = pattern_str.strip_prefix("~/") {
            if let Some(home) = dirs::home_dir() {
                home.join(relative).to_string_lossy().to_string()
            } else {
                result.add_error("Cannot expand home directory");
                return result;
            }
        } else {
            pattern_str.to_string()
        };

        match glob::glob(&expanded) {
            Ok(paths) => {
                for entry in paths.filter_map(|p| p.ok()) {
                    if self.is_cancelled() {
                        result.cancelled = true;
                        break;
                    }
                    let scan = self.scan_glob_match(&entry);
                    result.merge(scan);
                }
            }
            Err(e) => {
                result.add_error(format!("Invalid glob pattern: {}", e));
            }
        }

        result
    }

    fn scan_glob_match(&self, path: &Path) -> ScanResult {
        let mut result = ScanResult::new();

        let audit = self.security.audit(path);
        if !audit.is_safe {
            for violation in audit.violations {
                result.add_security_violation(violation.to_string());
            }
            return result;
        }

        if !path.exists() {
            result.add_skipped(path.to_path_buf(), "Path does not exist");
            return result;
        }

        let metadata = match std::fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(err) => {
                result.add_error(format!(
                    "Cannot read metadata for {}: {}",
                    path.display(),
                    err
                ));
                return result;
            }
        };

        let entry_audit = self.security.audit_for_deletion(path);
        if !entry_audit.is_safe {
            for violation in entry_audit.violations {
                result.add_skipped(path.to_path_buf(), violation.to_string());
            }
            return result;
        }

        if metadata.is_dir() {
            return self.scan_directory(path, false);
        }

        result.add_file(FileEntry::new(
            path.to_path_buf(),
            metadata.len(),
            false,
            metadata.file_type().is_symlink(),
        ));
        result
    }

    fn matches_pattern(name: &str, pattern: &str) -> bool {
        if let Some(middle) = pattern
            .strip_prefix('*')
            .and_then(|value| value.strip_suffix('*'))
        {
            name.contains(middle)
        } else if let Some(suffix) = pattern.strip_prefix('*') {
            name.ends_with(suffix)
        } else if let Some(prefix) = pattern.strip_suffix('*') {
            name.starts_with(prefix)
        } else {
            name == pattern
        }
    }
}

impl Default for Scanner {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::fs::FileTimes;
    use std::time::{Duration, SystemTime};
    use tempfile::TempDir;

    #[test]
    fn browser_scan_only_targets_selected_chrome_data_files() {
        // Yandex shares Chrome's profile layout and is unlikely to be running
        // on the test machine; a running browser is skipped entirely.
        let dir = TempDir::new().unwrap();
        let profile = dir.path().join("Default");
        fs::create_dir_all(profile.join("Cache/Cache_Data")).unwrap();
        fs::create_dir_all(profile.join("Code Cache/js")).unwrap();
        fs::create_dir_all(profile.join("GPUCache")).unwrap();
        fs::create_dir_all(profile.join("GrShaderCache")).unwrap();
        fs::create_dir_all(profile.join("GraphiteDawnCache")).unwrap();
        fs::write(profile.join("Cookies"), b"cookies").unwrap();
        fs::write(profile.join("History"), b"history").unwrap();
        fs::write(profile.join("Preferences"), b"prefs").unwrap();
        fs::write(profile.join("Bookmarks"), b"bookmarks").unwrap();
        fs::write(profile.join("Cache/index"), b"cache").unwrap();
        fs::write(profile.join("Code Cache/js/index"), b"code-cache").unwrap();
        fs::write(profile.join("GPUCache/data_0"), b"gpu-cache").unwrap();
        fs::write(profile.join("GrShaderCache/data_1"), b"shader-cache").unwrap();
        fs::write(profile.join("GraphiteDawnCache/data_2"), b"graphite-cache").unwrap();

        let mut cookies = BrowserRule::new(BrowserType::Yandex, BrowserDataType::Cookies);
        cookies.enabled = true;
        cookies.custom_path = Some(dir.path().to_path_buf());

        let mut history = BrowserRule::new(BrowserType::Yandex, BrowserDataType::History);
        history.enabled = true;
        history.custom_path = Some(dir.path().to_path_buf());

        let mut downloads = BrowserRule::new(BrowserType::Yandex, BrowserDataType::DownloadHistory);
        downloads.enabled = true;
        downloads.custom_path = Some(dir.path().to_path_buf());

        let mut cache = BrowserRule::new(BrowserType::Yandex, BrowserDataType::Cache);
        cache.enabled = true;
        cache.custom_path = Some(dir.path().to_path_buf());

        let scanner = Scanner::new();
        let result = scanner.scan_browser_rules(&[cookies, history, downloads, cache]);

        let file_paths: HashSet<PathBuf> = result
            .files
            .iter()
            .map(|entry| entry.path.clone())
            .collect();
        let dir_paths: HashSet<PathBuf> = result
            .directories
            .iter()
            .map(|entry| entry.path.clone())
            .collect();

        assert!(file_paths.contains(&profile.join("Cookies")));
        assert!(file_paths.contains(&profile.join("History")));
        assert!(file_paths.contains(&profile.join("Cache/index")));
        assert!(file_paths.contains(&profile.join("Code Cache/js/index")));
        assert!(file_paths.contains(&profile.join("GPUCache/data_0")));
        assert!(file_paths.contains(&profile.join("GrShaderCache/data_1")));
        assert!(file_paths.contains(&profile.join("GraphiteDawnCache/data_2")));
        assert!(!file_paths.contains(&profile.join("Preferences")));
        assert!(!file_paths.contains(&profile.join("Bookmarks")));
        assert_eq!(
            file_paths
                .iter()
                .filter(|path| **path == profile.join("History"))
                .count(),
            1
        );
        assert!(dir_paths.contains(&profile.join("Cache/Cache_Data")));
        assert!(dir_paths.contains(&profile.join("Code Cache/js")));
        assert!(!dir_paths.contains(&profile));
    }

    #[test]
    fn browser_scan_supports_website_storage_and_crash_reports() {
        let dir = TempDir::new().unwrap();
        let profile = dir.path().join("Default");
        fs::create_dir_all(profile.join("Local Storage/leveldb")).unwrap();
        fs::create_dir_all(dir.path().join("Crash Reports/completed")).unwrap();
        fs::write(profile.join("Local Storage/leveldb/data"), b"site-data").unwrap();
        fs::write(
            dir.path().join("Crash Reports/completed/report.dmp"),
            b"crash",
        )
        .unwrap();
        fs::write(profile.join("Bookmarks"), b"keep").unwrap();

        let mut site_data = BrowserRule::new(BrowserType::Yandex, BrowserDataType::SiteData);
        site_data.enabled = true;
        site_data.custom_path = Some(dir.path().to_path_buf());

        let mut crash_reports =
            BrowserRule::new(BrowserType::Yandex, BrowserDataType::CrashReports);
        crash_reports.enabled = true;
        crash_reports.custom_path = Some(dir.path().to_path_buf());

        let result = Scanner::new().scan_browser_rules(&[site_data, crash_reports]);
        let file_paths: HashSet<PathBuf> = result
            .files
            .iter()
            .map(|entry| entry.path.clone())
            .collect();

        assert!(file_paths.contains(&profile.join("Local Storage/leveldb/data")));
        assert!(file_paths.contains(&dir.path().join("Crash Reports/completed/report.dmp")));
        assert!(!file_paths.contains(&profile.join("Bookmarks")));
    }

    #[test]
    fn website_storage_scan_keeps_extension_data() {
        let dir = TempDir::new().unwrap();
        let indexed_db = dir.path().join("Default/IndexedDB");
        let site = indexed_db.join("https_example.com_0.indexeddb.leveldb");
        let extension = indexed_db.join("chrome-extension_abcdefgh_0.indexeddb.leveldb");
        fs::create_dir_all(&site).unwrap();
        fs::create_dir_all(&extension).unwrap();
        fs::write(site.join("000001.log"), b"site").unwrap();
        fs::write(extension.join("000001.log"), b"wallet").unwrap();

        let mut site_data = BrowserRule::new(BrowserType::Yandex, BrowserDataType::SiteData);
        site_data.enabled = true;
        site_data.custom_path = Some(dir.path().to_path_buf());

        let result = Scanner::new().scan_browser_rules(&[site_data]);
        let paths: HashSet<PathBuf> = result.files.iter().map(|e| e.path.clone()).collect();
        assert!(paths.contains(&site.join("000001.log")));
        assert!(result
            .files
            .iter()
            .chain(&result.directories)
            .all(|entry| !entry.path.starts_with(&extension)));
        assert_eq!(result.total_size, 4);
    }

    #[test]
    fn firefox_extension_storage_is_recognised() {
        let profile = Path::new("/home/u/.mozilla/firefox/abc.default/storage/default");
        assert!(Scanner::is_extension_storage(&profile.join(
            "moz-extension+++1b2c^userContextId=4294967295/idb/x.sqlite"
        )));
        assert!(!Scanner::is_extension_storage(
            &profile.join("https+++example.com/ls/data.sqlite")
        ));
    }

    #[test]
    fn app_glob_rules_can_target_files() {
        let dir = TempDir::new().unwrap();
        let state_dir = dir.path().join("state");
        fs::create_dir_all(state_dir.join("app")).unwrap();
        fs::write(state_dir.join("root.log"), b"root-log").unwrap();
        fs::write(state_dir.join("root.txt"), b"root-text").unwrap();
        fs::write(state_dir.join("app/app.log"), b"app-log").unwrap();

        let mut top_level_logs =
            AppRule::new("User State Logs", "XDG state logs", state_dir.join("*.log"));
        top_level_logs.enabled = true;

        let mut nested_logs = AppRule::new(
            "Application State Logs",
            "Per-application XDG state logs",
            state_dir.join("*/*.log"),
        );
        nested_logs.enabled = true;

        let scanner = Scanner::new();
        let result = scanner.scan_app_rules(&[top_level_logs, nested_logs]);
        let file_paths: HashSet<PathBuf> = result
            .files
            .iter()
            .map(|entry| entry.path.clone())
            .collect();

        assert!(file_paths.contains(&state_dir.join("root.log")));
        assert!(file_paths.contains(&state_dir.join("app/app.log")));
        assert!(!file_paths.contains(&state_dir.join("root.txt")));
    }

    #[test]
    fn subfolder_search_finds_targets_and_covers_their_contents() {
        let dir = TempDir::new().unwrap();
        let projects = dir.path().join("Developer");
        let alpha_target = projects.join("alpha/target");
        let beta_target = projects.join("nested/beta/target");
        fs::create_dir_all(alpha_target.join("debug/deps")).unwrap();
        fs::create_dir_all(&beta_target).unwrap();
        fs::write(alpha_target.join("debug/deps/app.rlib"), b"rlib").unwrap();
        fs::write(alpha_target.join("binary"), b"bin").unwrap();
        fs::write(beta_target.join("artifact.o"), b"obj").unwrap();
        fs::create_dir_all(projects.join("docs")).unwrap();
        fs::write(projects.join("docs/readme.md"), b"keep").unwrap();

        let mut rule = CustomRule::new("Build folders", projects.clone());
        rule.enabled = true;
        rule.deletion_mode = DeletionMode::FilesAndDirectories;
        rule.subfolder_name = Some("target".to_string());

        let result = Scanner::new().scan_custom_rules(&[rule]);

        let dir_paths: HashSet<PathBuf> = result
            .directories
            .iter()
            .map(|entry| entry.path.clone())
            .collect();
        let file_paths: HashSet<PathBuf> = result
            .files
            .iter()
            .map(|entry| entry.path.clone())
            .collect();

        assert!(dir_paths.contains(&alpha_target));
        assert!(dir_paths.contains(&beta_target));
        assert!(dir_paths.contains(&alpha_target.join("debug")));
        assert!(file_paths.contains(&alpha_target.join("debug/deps/app.rlib")));
        assert!(file_paths.contains(&beta_target.join("artifact.o")));

        assert!(!dir_paths.contains(&projects.join("docs")));
        assert!(!file_paths.contains(&projects.join("docs/readme.md")));
    }

    #[test]
    fn subfolder_search_files_only_mode_never_lists_directories() {
        let dir = TempDir::new().unwrap();
        let projects = dir.path().join("Developer");
        let target = projects.join("project/target");
        fs::create_dir_all(target.join("debug")).unwrap();
        fs::write(target.join("debug/app.rlib"), b"rlib").unwrap();

        let mut rule = CustomRule::new("Build folders", projects);
        rule.enabled = true;
        rule.deletion_mode = DeletionMode::FilesOnly;
        rule.subfolder_name = Some("target".to_string());

        let result = Scanner::new().scan_custom_rules(&[rule]);

        assert_eq!(result.files.len(), 1);
        assert_eq!(result.files[0].path, target.join("debug/app.rlib"));
        assert!(result.directories.is_empty());
    }

    #[test]
    fn subfolder_search_reports_when_nothing_matches() {
        let dir = TempDir::new().unwrap();
        let projects = dir.path().join("Developer");
        fs::create_dir_all(projects.join("project/src")).unwrap();

        let mut rule = CustomRule::new("Build folders", projects.clone());
        rule.enabled = true;
        rule.deletion_mode = DeletionMode::FilesAndDirectories;
        rule.subfolder_name = Some("target".to_string());

        let result = Scanner::new().scan_custom_rules(&[rule]);

        assert!(result.files.is_empty());
        assert!(result.directories.is_empty());
        assert!(result.skipped.iter().any(|(path, reason)| reason
            .contains("No subdirectories matching 'target'")
            && path.ends_with("Developer")));
    }

    #[test]
    fn subfolder_search_supports_nested_patterns_like_target_debug() {
        let dir = TempDir::new().unwrap();
        let projects = dir.path().join("Developer");

        let p1_debug = projects.join("p1/target/debug");
        fs::create_dir_all(p1_debug.join("deps")).unwrap();
        fs::write(p1_debug.join("deps/app.rlib"), b"rlib").unwrap();
        fs::create_dir_all(projects.join("p1/target/release")).unwrap();
        fs::write(projects.join("p1/target/release/app.bin"), b"keep").unwrap();

        let p2_debug = projects.join("p2/target/debug");
        fs::create_dir_all(&p2_debug).unwrap();
        fs::write(p2_debug.join("artifact.o"), b"obj").unwrap();

        let bare_debug = projects.join("p3/debug");
        fs::create_dir_all(&bare_debug).unwrap();
        fs::write(bare_debug.join("keep.txt"), b"keep").unwrap();

        let mut rule = CustomRule::new("Debug build folders", projects.clone());
        rule.enabled = true;
        rule.deletion_mode = DeletionMode::FilesAndDirectories;
        rule.subfolder_name = Some("target/debug".to_string());

        let result = Scanner::new().scan_custom_rules(&[rule]);

        let dir_paths: HashSet<PathBuf> = result
            .directories
            .iter()
            .map(|entry| entry.path.clone())
            .collect();
        let file_paths: HashSet<PathBuf> = result
            .files
            .iter()
            .map(|entry| entry.path.clone())
            .collect();

        assert!(dir_paths.contains(&p1_debug));
        assert!(dir_paths.contains(&p2_debug));
        assert!(file_paths.contains(&p1_debug.join("deps/app.rlib")));
        assert!(file_paths.contains(&p2_debug.join("artifact.o")));

        assert!(!dir_paths.contains(&projects.join("p1/target")));
        assert!(!dir_paths.contains(&projects.join("p1/target/release")));
        assert!(!file_paths.contains(&projects.join("p1/target/release/app.bin")));
        assert!(!dir_paths.contains(&bare_debug));
        assert!(!file_paths.contains(&bare_debug.join("keep.txt")));
    }

    #[test]
    fn subfolder_search_rejects_traversal_patterns() {
        let dir = TempDir::new().unwrap();
        let projects = dir.path().join("Developer");
        fs::create_dir_all(projects.join("project/src")).unwrap();

        let mut rule = CustomRule::new("Escape attempt", projects);
        rule.enabled = true;
        rule.deletion_mode = DeletionMode::FilesAndDirectories;
        rule.subfolder_name = Some("../escape".to_string());

        let result = Scanner::new().scan_custom_rules(&[rule]);

        assert!(result.files.is_empty());
        assert!(result.directories.is_empty());
        assert!(result
            .errors
            .iter()
            .any(|error| error.contains("Invalid subfolder search pattern")));
    }

    #[test]
    fn find_matching_subdirectories_prunes_nesting_and_ignores_symlinks() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("projects");
        let outer = root.join("one/target");
        let inner = outer.join("deps/target");
        fs::create_dir_all(&inner).unwrap();
        fs::create_dir_all(root.join("two/target")).unwrap();
        fs::create_dir_all(root.join("three")).unwrap();

        let outside = dir.path().join("outside");
        fs::create_dir_all(outside.join("target")).unwrap();
        std::os::unix::fs::symlink(outside.join("target"), root.join("three/target")).unwrap();

        let scanner = Scanner::new();

        let matches = scanner.find_matching_subdirectories(&root, "target");

        assert_eq!(matches.len(), 2);
        assert!(matches.contains(&outer));
        assert!(matches.contains(&root.join("two/target")));
        assert!(!matches.iter().any(|path| path.starts_with(&inner)));
        assert!(!matches.contains(&root.join("three/target")));

        // Nested relative-path patterns only match full suffix chains.
        let chain = root.join("four/build/target");
        let chain_debug = chain.join("debug");
        fs::create_dir_all(&chain_debug).unwrap();
        fs::create_dir_all(root.join("five/build")).unwrap();
        fs::create_dir_all(root.join("six/other/build")).unwrap();

        let chain_matches = scanner.find_matching_subdirectories(&root, "build/target");
        assert_eq!(chain_matches, vec![chain.clone()]);
        assert_eq!(
            scanner.find_matching_subdirectories(&root, "target/debug"),
            vec![chain_debug]
        );

        // Invalid patterns never match anything.
        assert!(scanner.find_matching_subdirectories(&root, "..").is_empty());
        assert!(scanner.find_matching_subdirectories(&root, "  ").is_empty());
    }

    #[test]
    fn cargo_only_search_skips_target_folders_without_the_cargo_tag() {
        const CARGO_TAG: &str = "Signature: 8a477f597d28d172789f06886806bc55\n# This file is a cache directory tag created by cargo.\n";
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("projects");

        let rust = root.join("rust-app/target");
        fs::create_dir_all(rust.join("debug")).unwrap();
        fs::write(rust.join("CACHEDIR.TAG"), CARGO_TAG).unwrap();

        // A hand-made "target" with screenshots and no tag stays untouched,
        // but a real Cargo folder nested below it is still found.
        let handmade = root.join("notes/target");
        fs::create_dir_all(&handmade).unwrap();
        fs::write(handmade.join("shot.png"), b"png").unwrap();
        let nested = handmade.join("sub/target");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("CACHEDIR.TAG"), CARGO_TAG).unwrap();

        // Another tool's cache tag is not Cargo's.
        let other = root.join("other/target");
        fs::create_dir_all(&other).unwrap();
        fs::write(
            other.join("CACHEDIR.TAG"),
            "Signature: 8a477f597d28d172789f06886806bc55\n# created by some other tool\n",
        )
        .unwrap();

        // A symlinked tag is not trusted.
        let linked = root.join("linked/target");
        fs::create_dir_all(&linked).unwrap();
        std::os::unix::fs::symlink(rust.join("CACHEDIR.TAG"), linked.join("CACHEDIR.TAG")).unwrap();

        let scanner = Scanner::new();
        let mut matches = scanner.find_matching_subdirectories_filtered(&root, "target", true);
        matches.sort();
        assert_eq!(matches, vec![nested.clone(), rust.clone()]);

        // "target/debug" checks the tag on its "target" parent.
        assert_eq!(
            scanner.find_matching_subdirectories_filtered(&root, "target/debug", true),
            vec![rust.join("debug")]
        );

        // Without the filter every same-named folder still matches.
        assert_eq!(
            scanner
                .find_matching_subdirectories_filtered(&root, "target", false)
                .len(),
            4
        );
    }

    #[test]
    fn browser_scan_covers_every_existing_install_root() {
        let dir = TempDir::new().unwrap();
        let native = dir.path().join("native");
        let flatpak = dir.path().join("flatpak");
        let snap = dir.path().join("snap");
        fs::create_dir_all(&native).unwrap();
        fs::create_dir_all(&flatpak).unwrap();

        let roots = Scanner::browser_scan_roots(vec![native.clone(), flatpak.clone(), snap]);
        assert_eq!(roots, vec![native, flatpak]);
    }

    #[test]
    fn browser_scan_keeps_the_first_root_when_none_exist() {
        let dir = TempDir::new().unwrap();
        let native = dir.path().join("native");
        let roots = Scanner::browser_scan_roots(vec![native.clone(), dir.path().join("flatpak")]);
        assert_eq!(roots, vec![native]);
    }

    #[test]
    fn firefox_history_is_skipped_as_unsafe() {
        let dir = TempDir::new().unwrap();
        let profile = dir.path().join("abcd.default-release");
        fs::create_dir_all(&profile).unwrap();
        fs::write(profile.join("places.sqlite"), b"places").unwrap();

        let mut history = BrowserRule::new(BrowserType::Firefox, BrowserDataType::History);
        history.enabled = true;
        history.custom_path = Some(dir.path().to_path_buf());

        let scanner = Scanner::new();
        let result = scanner.scan_browser_rules(&[history]);

        assert!(result.files.is_empty());
        assert!(result.directories.is_empty());
        assert_eq!(result.skipped.len(), 1);
    }

    #[test]
    fn cleanup_scan_never_follows_directory_symlinks() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("root");
        let target = dir.path().join("target");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("keep.log"), b"log").unwrap();

        let link = root.join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let without_links = Scanner::new().scan_directory(&root, false);
        let without_paths: HashSet<PathBuf> = without_links
            .files
            .iter()
            .map(|entry| entry.path.clone())
            .collect();
        assert!(!without_paths.contains(&link.join("keep.log")));

        let with_links = Scanner::with_options(ScanOptions {
            ..Default::default()
        })
        .scan_directory(&root, false);
        let with_paths: HashSet<PathBuf> = with_links
            .files
            .iter()
            .map(|entry| entry.path.clone())
            .collect();
        assert!(!with_paths.contains(&link.join("keep.log")));

        let cleaned = crate::services::Cleaner::new().clean(&with_links);
        assert!(cleaned.deleted_files.is_empty());
        assert!(target.join("keep.log").exists());
    }

    #[test]
    fn external_cancellation_marks_scan_result() {
        let dir = TempDir::new().unwrap();
        let cancellation = Arc::new(AtomicBool::new(true));
        let scanner = Scanner::with_options_and_cancellation(ScanOptions::default(), cancellation);

        let result = scanner.scan_directory(dir.path(), false);

        assert!(result.cancelled);
    }

    #[test]
    fn application_log_scan_only_includes_old_log_files() {
        let dir = TempDir::new().unwrap();
        let app_dir = dir.path().join("example-app");
        fs::create_dir_all(&app_dir).unwrap();

        let old_log = app_dir.join("application.log");
        let rotated_log = app_dir.join("application.log.1");
        let recent_log = app_dir.join("recent.log");
        let unrelated_file = app_dir.join("keep.txt");
        fs::write(&old_log, b"old log").unwrap();
        fs::write(&rotated_log, b"rotated log").unwrap();
        fs::write(&recent_log, b"recent log").unwrap();
        fs::write(&unrelated_file, b"not a log").unwrap();

        let old_time = SystemTime::now() - Duration::from_secs(31 * 86_400);
        let old_times = FileTimes::new().set_modified(old_time);
        fs::File::options()
            .write(true)
            .open(&old_log)
            .unwrap()
            .set_times(old_times)
            .unwrap();
        fs::File::options()
            .write(true)
            .open(&rotated_log)
            .unwrap()
            .set_times(old_times)
            .unwrap();

        let result = Scanner::new().scan_application_log_paths(&[dir.path().to_path_buf()], 30);
        let paths: HashSet<_> = result.files.iter().map(|entry| &entry.path).collect();

        assert!(paths.contains(&old_log));
        assert!(paths.contains(&rotated_log));
        assert!(!paths.contains(&recent_log));
        assert!(!paths.contains(&unrelated_file));
    }

    #[test]
    fn application_log_scan_never_follows_symlinks() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("logs");
        let outside = dir.path().join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let outside_log = outside.join("outside.log");
        fs::write(&outside_log, b"outside log").unwrap();
        let old_time = SystemTime::now() - Duration::from_secs(31 * 86_400);
        fs::File::options()
            .write(true)
            .open(&outside_log)
            .unwrap()
            .set_times(FileTimes::new().set_modified(old_time))
            .unwrap();
        std::os::unix::fs::symlink(&outside, root.join("linked-logs")).unwrap();

        let scanner = Scanner::with_options(ScanOptions {
            log_retention_days: 30,
        });
        let result = scanner.scan_application_log_paths(&[root], 30);

        assert!(result.files.is_empty());
    }

    #[test]
    fn single_file_root_is_a_target() {
        let dir = TempDir::new().unwrap();
        let file = dir.path().join(".xsession-errors");
        fs::write(&file, b"log").unwrap();

        let result = Scanner::new().scan_directory(&file, false);
        assert_eq!(result.files.len(), 1);
        assert_eq!(result.files[0].path, file);
    }

    #[test]
    fn sockets_and_fifos_are_never_targets() {
        let dir = TempDir::new().unwrap();
        let _socket = match std::os::unix::net::UnixListener::bind(dir.path().join("agent.sock")) {
            Ok(socket) => Some(socket),
            // Restricted build environments can prohibit socket creation. The
            // FIFO below still exercises exclusion of special files there.
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => None,
            Err(error) => panic!("Could not create test socket: {error}"),
        };
        use std::os::unix::ffi::OsStrExt;
        let fifo_path =
            std::ffi::CString::new(dir.path().join("pipe").as_os_str().as_bytes()).unwrap();
        // SAFETY: the path is a valid NUL-terminated string.
        assert_eq!(unsafe { libc::mkfifo(fifo_path.as_ptr(), 0o600) }, 0);
        fs::write(dir.path().join("old.tmp"), b"x").unwrap();

        let result = Scanner::new().scan_directory(dir.path(), false);
        let names: Vec<_> = result
            .files
            .iter()
            .map(|f| f.path.file_name().unwrap().to_owned())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("old.tmp")]);
    }

    #[test]
    fn overlapping_system_rules_list_each_file_once() {
        let dir = TempDir::new().unwrap();
        let cache = dir.path().join("cache");
        let thumbs = cache.join("thumbnails/normal");
        fs::create_dir_all(&thumbs).unwrap();
        fs::write(thumbs.join("a.png"), vec![0u8; 1000]).unwrap();
        fs::write(thumbs.join("b.png"), vec![0u8; 1000]).unwrap();

        let mut user_cache = SystemRule::new(SystemRuleType::UserCache);
        user_cache.enabled = true;
        user_cache.custom_paths = Some(vec![cache.clone()]);

        let mut thumbnails = SystemRule::new(SystemRuleType::Thumbnails);
        thumbnails.enabled = true;
        thumbnails.custom_paths = Some(vec![cache.join("thumbnails")]);

        let result = Scanner::new().scan_system_rules(&[user_cache, thumbnails]);
        let a = thumbs.join("a.png");
        let dupes = result.files.iter().filter(|f| f.path == a).count();
        assert_eq!(dupes, 1, "expected dedup but got {} copies", dupes);
    }
}
