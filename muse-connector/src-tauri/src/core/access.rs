use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{config::BridgeConfig, path_guard};

pub const ERR_NOT_AUTHORIZED: &str = "operation is not authorized";
pub const ERR_PROTECTED: &str = "protected path";
pub(super) const ERR_REPARSE: &str = "reparse points are not authorized";
#[cfg_attr(windows, allow(dead_code))]
pub const UNIX_ROOT_ALIAS: &str = "root";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScopeMode {
    #[default]
    Folders,
    Full,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrantScope {
    #[default]
    Off,
    Folders,
    AllLocal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Search,
    Read,
    Write,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FolderGrant {
    pub search: bool,
    pub read: bool,
    pub write: bool,
}

impl FolderGrant {
    fn permits(self, operation: Operation) -> bool {
        match operation {
            Operation::Search => self.search,
            Operation::Read => self.read,
            Operation::Write => self.write,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SanitizedRootIssue {
    pub alias: String,
    pub path: PathBuf,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccessPolicy {
    pub mode: ScopeMode,
    pub roots: BTreeMap<String, PathBuf>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub network_roots: BTreeMap<String, PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_grants: Option<BTreeMap<String, FolderGrant>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disks: Option<BTreeSet<String>>,
    pub search: GrantScope,
    pub read: GrantScope,
    pub write: GrantScope,
}

impl AccessPolicy {
    /// Legacy grants supply an editable baseline; search is granted explicitly.
    pub fn from_legacy(config: &BridgeConfig) -> Self {
        if config.roots.is_empty() {
            return Self::default();
        }
        Self {
            mode: ScopeMode::Folders,
            roots: config.roots.clone(),
            network_roots: BTreeMap::new(),
            folder_grants: None,
            disks: None,
            search: GrantScope::Off,
            read: GrantScope::Folders,
            write: if config.read_only {
                GrantScope::Off
            } else {
                GrantScope::Folders
            },
        }
    }

    /// 判断给定 `(alias, path)` 是否为网络根目录：
    /// 除了实时 `is_network_path(path)` 探测（Windows UNC、macOS `statfs` 远程挂载卷），
    /// 已登记在 `network_roots` 中的别名在 macOS 卸载离线期间仍保持网络根属性，避免误判为本地卷。
    pub(crate) fn is_network_root_entry(&self, alias: &str, path: &Path) -> bool {
        self.network_roots.contains_key(alias) || is_network_path(path)
    }

    pub fn grant(&self, operation: Operation) -> GrantScope {
        match operation {
            Operation::Search => self.search,
            Operation::Read => self.read,
            Operation::Write => self.write,
        }
    }

    /// The operation's chosen realm is checked separately by `roots_for` and `resolve`.
    pub fn permits_folder(&self, alias: &str, operation: Operation) -> bool {
        self.roots.contains_key(alias)
            && self.folder_grants.as_ref().is_none_or(|grants| {
                grants
                    .get(alias)
                    .is_some_and(|grant| grant.permits(operation))
            })
    }

    pub fn validate(
        &self,
        protected: &[PathBuf],
        development_home: Option<&Path>,
    ) -> Result<(), String> {
        self.validate_inner(protected, development_home, false, None, None)
    }

    /// Startup load validation: skips synchronous network probes for UNC roots
    /// so an offline SMB share never stalls launch or blocks local drives.
    pub fn validate_loaded(
        &self,
        protected: &[PathBuf],
        development_home: Option<&Path>,
    ) -> Result<(), String> {
        self.validate_inner(protected, development_home, true, None, None)
    }

    pub fn validate_loaded_with_known_network(
        &self,
        protected: &[PathBuf],
        development_home: Option<&Path>,
        known_network_aliases: &BTreeSet<String>,
    ) -> Result<(), String> {
        self.validate_inner(
            protected,
            development_home,
            true,
            None,
            Some(known_network_aliases),
        )
    }

    /// Save validation that preserves already-saved network roots even if their
    /// share is currently offline while still validating newly added network roots.
    pub fn validate_with_saved(
        &self,
        protected: &[PathBuf],
        development_home: Option<&Path>,
        saved: Option<&AccessPolicy>,
    ) -> Result<(), String> {
        self.validate_inner(protected, development_home, false, saved, None)
    }

    pub fn validate_with_saved_known_network(
        &self,
        protected: &[PathBuf],
        development_home: Option<&Path>,
        saved: Option<&AccessPolicy>,
        known_network_aliases: Option<&BTreeSet<String>>,
    ) -> Result<(), String> {
        self.validate_inner(
            protected,
            development_home,
            false,
            saved,
            known_network_aliases,
        )
    }

    /// Startup load sanitization: when a previously saved `file-access.json` contains an
    /// individually stale or invalid root entry (for example a removed local folder,
    /// unplugged volume, or a manually inserted drive root under `roots`), isolate and
    /// drop only the offending entry so the remaining valid roots keep serving instead of
    /// taking the whole API offline with 502. Security red-lines (protected paths,
    /// development-home escapes, or structural mode/scope violations) still fail closed.
    pub fn sanitize_loaded(
        &mut self,
        protected: &[PathBuf],
        development_home: Option<&Path>,
    ) -> Result<Vec<SanitizedRootIssue>, String> {
        self.sanitize_loaded_with_known_network(protected, development_home, &BTreeSet::new())
    }

    pub fn sanitize_loaded_with_known_network(
        &mut self,
        protected: &[PathBuf],
        development_home: Option<&Path>,
        known_network_aliases: &BTreeSet<String>,
    ) -> Result<Vec<SanitizedRootIssue>, String> {
        if self
            .validate_loaded_with_known_network(protected, development_home, known_network_aliases)
            .is_ok()
        {
            return Ok(Vec::new());
        }
        let grants = [self.search, self.read, self.write];
        if self.mode == ScopeMode::Folders && grants.contains(&GrantScope::AllLocal) {
            return Err(self
                .validate_loaded_with_known_network(
                    protected,
                    development_home,
                    known_network_aliases,
                )
                .unwrap_err());
        }
        if let Some(disks) = &self.disks
            && (self.mode != ScopeMode::Full
                || !grants.contains(&GrantScope::AllLocal)
                || disks.is_empty()
                || disks
                    .iter()
                    .any(|alias| !valid_disk_alias(alias, development_home.is_some())))
        {
            return Err(self
                .validate_loaded_with_known_network(
                    protected,
                    development_home,
                    known_network_aliases,
                )
                .unwrap_err());
        }
        if self
            .folder_grants
            .as_ref()
            .is_some_and(|grants| grants.keys().ne(self.roots.keys()))
        {
            return Err(self
                .validate_loaded_with_known_network(
                    protected,
                    development_home,
                    known_network_aliases,
                )
                .unwrap_err());
        }
        if !self.network_roots.is_empty()
            && (self.mode != ScopeMode::Full
                || !grants.contains(&GrantScope::AllLocal)
                || development_home.is_some())
        {
            return Err(self
                .validate_loaded_with_known_network(
                    protected,
                    development_home,
                    known_network_aliases,
                )
                .unwrap_err());
        }
        let dev_home = development_home
            .map(std::fs::canonicalize)
            .transpose()
            .map_err(|_| {
                crate::profile::msg(
                    "开发数据目录不可用",
                    "The development data directory is unavailable",
                    "開発データディレクトリは利用できません",
                    "개발 데이터 디렉터리를 사용할 수 없습니다",
                )
            })?;

        let mut removed = Vec::new();
        let mut bad_roots = Vec::new();
        for (alias, path) in &self.roots {
            if protected_path(path, protected) {
                return Err(ERR_PROTECTED.to_string());
            }
            let known_network = known_network_aliases.contains(alias);
            if (known_network || is_network_path(path)) && dev_home.is_some() {
                return Err(crate::profile::msg(
                    "开发模式只允许开放独立开发数据目录内的测试文件夹",
                    "Development mode may only share test folders inside the separate development data directory",
                    "開発モードでは、個別の開発データディレクトリ内のテストフォルダーのみ共有できます",
                    "개발 모드에서는 별도의 개발 데이터 디렉터리 안에 있는 테스트 폴더만 공유할 수 있습니다",
                ));
            }
            if let Err(reason) = validate_root_entry(
                alias,
                path,
                protected,
                dev_home.as_deref(),
                true,
                None,
                known_network,
                Some(known_network_aliases),
            ) {
                if reason == ERR_PROTECTED
                    || (dev_home.is_some()
                        && std::fs::canonicalize(path)
                            .is_ok_and(|real| !within(&real, dev_home.as_deref().unwrap())))
                {
                    return Err(reason);
                }
                bad_roots.push(alias.clone());
                removed.push(SanitizedRootIssue {
                    alias: alias.clone(),
                    path: path.clone(),
                    reason,
                });
            }
        }
        for alias in &bad_roots {
            self.roots.remove(alias);
            if let Some(grants) = self.folder_grants.as_mut() {
                grants.remove(alias);
            }
        }

        let mut bad_network_roots = Vec::new();
        for (alias, path) in &self.network_roots {
            if protected_path(path, protected) {
                return Err(ERR_PROTECTED.to_string());
            }
            if let Err(reason) =
                validate_network_root_entry(alias, path, &self.roots, protected, true, None, None)
            {
                if reason == ERR_PROTECTED {
                    return Err(reason);
                }
                bad_network_roots.push(alias.clone());
                removed.push(SanitizedRootIssue {
                    alias: alias.clone(),
                    path: path.clone(),
                    reason,
                });
            }
        }
        for alias in &bad_network_roots {
            self.network_roots.remove(alias);
        }

        self.validate_loaded_with_known_network(
            protected,
            development_home,
            known_network_aliases,
        )?;
        Ok(removed)
    }

    fn validate_inner(
        &self,
        protected: &[PathBuf],
        development_home: Option<&Path>,
        allow_offline_network: bool,
        saved: Option<&AccessPolicy>,
        known_network_aliases: Option<&BTreeSet<String>>,
    ) -> Result<(), String> {
        let grants = [self.search, self.read, self.write];
        if self.mode == ScopeMode::Folders && grants.contains(&GrantScope::AllLocal) {
            return Err(crate::profile::msg(
                "全盘访问需要选择管理本机磁盘",
                "Full-disk access requires choosing Manage local disks",
                "フルディスクアクセスには「ローカルディスクの管理」での選択が必要です",
                "전체 디스크 액세스에는 '로컬 디스크 관리'에서 선택해야 합니다",
            ));
        }
        if let Some(disks) = &self.disks {
            if self.mode != ScopeMode::Full || !grants.contains(&GrantScope::AllLocal) {
                return Err(crate::profile::msg(
                    "选择指定磁盘需要至少一项操作使用磁盘授权",
                    "Choosing specific disks requires at least one operation to use disk authorization",
                    "特定のディスクを選択するには、ディスク認可を使用する操作を少なくとも1つ指定してください",
                    "특정 디스크를 선택하려면 디스크 권한을 사용하는 작업을 하나 이상 지정해야 합니다",
                ));
            }
            if disks.is_empty()
                || disks
                    .iter()
                    .any(|alias| !valid_disk_alias(alias, development_home.is_some()))
            {
                return Err(crate::profile::msg(
                    "请至少选择一个有效的本机磁盘",
                    "Select at least one valid local disk",
                    "有効なローカルディスクを少なくとも1つ選択してください",
                    "유효한 로컬 디스크를 하나 이상 선택하세요",
                ));
            }
        }
        if !self.network_roots.is_empty() {
            if self.mode != ScopeMode::Full || !grants.contains(&GrantScope::AllLocal) {
                return Err(crate::profile::msg(
                    "附加网络文件夹需要选择管理本机磁盘",
                    "Additional network folders require choosing Manage local disks",
                    "追加のネットワークフォルダーには「ローカルディスクの管理」の選択が必要です",
                    "추가 네트워크 폴더에는 '로컬 디스크 관리'를 선택해야 합니다",
                ));
            }
            if development_home.is_some() {
                return Err(crate::profile::msg(
                    "开发模式只允许开放独立开发数据目录内的测试文件夹",
                    "Development mode may only share test folders inside the separate development data directory",
                    "開発モードでは、個別の開発データディレクトリ内のテストフォルダーのみ共有できます",
                    "개발 모드에서는 별도의 개발 데이터 디렉터리 안에 있는 테스트 폴더만 공유할 수 있습니다",
                ));
            }
        }
        if grants.contains(&GrantScope::Folders) && self.roots.is_empty() {
            return Err(crate::profile::msg(
                "请至少选择一个文件夹",
                "Select at least one folder",
                "フォルダーを少なくとも1つ選択してください",
                "폴더를 하나 이상 선택하세요",
            ));
        }
        if self
            .folder_grants
            .as_ref()
            .is_some_and(|grants| grants.keys().ne(self.roots.keys()))
        {
            return Err(crate::profile::msg(
                "文件夹权限必须与已选目录一一对应",
                "Folder permissions must correspond one-to-one with the selected folders",
                "フォルダーの権限は選択したフォルダーと1対1で対応していなければなりません",
                "폴더 권한은 선택한 폴더와 일대일로 일치해야 합니다",
            ));
        }
        let development_home = development_home
            .map(std::fs::canonicalize)
            .transpose()
            .map_err(|_| {
                crate::profile::msg(
                    "开发数据目录不可用",
                    "The development data directory is unavailable",
                    "開発データディレクトリは利用できません",
                    "개발 데이터 디렉터리를 사용할 수 없습니다",
                )
            })?;

        for (alias, path) in &self.roots {
            let known_network = known_network_aliases.is_some_and(|set| set.contains(alias));
            validate_root_entry(
                alias,
                path,
                protected,
                development_home.as_deref(),
                allow_offline_network,
                saved,
                known_network,
                known_network_aliases,
            )?;
        }
        for (alias, path) in &self.network_roots {
            validate_network_root_entry(
                alias,
                path,
                &self.roots,
                protected,
                allow_offline_network,
                saved,
                known_network_aliases,
            )?;
        }
        Ok(())
    }

    /// `local_roots` are discovered by the host rather than supplied by a caller.
    pub fn roots_for(
        &self,
        operation: Operation,
        local_roots: &BTreeMap<String, PathBuf>,
    ) -> Option<BTreeMap<String, PathBuf>> {
        match self.grant(operation) {
            GrantScope::Folders => Some(
                self.roots
                    .iter()
                    .filter(|(alias, _)| self.permits_folder(alias, operation))
                    .map(|(alias, path)| (alias.clone(), path.clone()))
                    .collect(),
            ),
            GrantScope::AllLocal if self.mode == ScopeMode::Full => {
                let mut combined: BTreeMap<String, PathBuf> = local_roots
                    .iter()
                    .filter(|(alias, _)| self.permits_root(alias, operation))
                    .map(|(alias, path)| (alias.clone(), path.clone()))
                    .collect();
                for (alias, path) in &self.network_roots {
                    combined
                        .entry(alias.clone())
                        .or_insert_with(|| path.clone());
                }
                Some(combined)
            }
            _ => None,
        }
    }

    fn permits_root(&self, alias: &str, operation: Operation) -> bool {
        match self.grant(operation) {
            GrantScope::AllLocal => self
                .disks
                .as_ref()
                .is_none_or(|disks| disks.contains(alias)),
            GrantScope::Folders => self.permits_folder(alias, operation),
            GrantScope::Off => false,
        }
    }

    pub fn resolve(
        &self,
        operation: Operation,
        local_roots: &BTreeMap<String, PathBuf>,
        protected: &[PathBuf],
        alias: &str,
        relative: &str,
    ) -> Result<PathBuf, &'static str> {
        self.resolve_file(operation, local_roots, protected, alias, relative)
            .map(|resolved| resolved.path)
    }

    pub(crate) fn resolve_file(
        &self,
        operation: Operation,
        local_roots: &BTreeMap<String, PathBuf>,
        protected: &[PathBuf],
        alias: &str,
        relative: &str,
    ) -> Result<path_guard::Resolved, &'static str> {
        match self.grant(operation) {
            GrantScope::Folders => {
                let root = self.roots.get(alias).ok_or(path_guard::ERR_UNKNOWN_ROOT)?;
                if !self.permits_folder(alias, operation) {
                    return Err(ERR_NOT_AUTHORIZED);
                }
                check_target(&self.roots, root, protected, alias, relative)
            }
            GrantScope::AllLocal if self.mode == ScopeMode::Full => {
                if let Some(root) = local_roots.get(alias) {
                    if !self.permits_root(alias, operation) {
                        return Err(ERR_NOT_AUTHORIZED);
                    }
                    check_target(local_roots, root, protected, alias, relative)
                } else if let Some(root) = self.network_roots.get(alias) {
                    check_target(&self.network_roots, root, protected, alias, relative)
                } else {
                    Err(path_guard::ERR_UNKNOWN_ROOT)
                }
            }
            _ => Err(ERR_NOT_AUTHORIZED),
        }
    }
}

fn is_valid_root_alias(alias: &str) -> bool {
    !alias.is_empty()
        && alias.trim() == alias
        && alias.len() <= 64
        && !alias.contains(['/', '\\', ':'])
        && !alias.chars().any(char::is_control)
}

fn is_preserved_network_path(
    path: &Path,
    saved: Option<&AccessPolicy>,
    known_network_aliases: Option<&BTreeSet<String>>,
) -> bool {
    saved.is_some_and(|prev| {
        prev.network_roots
            .values()
            .any(|existing| within(path, existing) && within(existing, path))
            || prev.roots.iter().any(|(alias, existing)| {
                let known = known_network_aliases.is_some_and(|set| set.contains(alias));
                (known || is_network_path(existing))
                    && within(path, existing)
                    && within(existing, path)
            })
    })
}

#[allow(clippy::too_many_arguments)]
fn validate_root_entry(
    alias: &str,
    path: &Path,
    protected: &[PathBuf],
    development_home: Option<&Path>,
    allow_offline_network: bool,
    saved: Option<&AccessPolicy>,
    known_network: bool,
    known_network_aliases: Option<&BTreeSet<String>>,
) -> Result<(), String> {
    if !is_valid_root_alias(alias) {
        return Err(crate::profile::msg(
            "目录别名无效",
            "The folder alias is invalid",
            "フォルダーのエイリアスが無効です",
            "폴더 별칭이 올바르지 않습니다",
        ));
    }
    if !is_directory_path(path) {
        return Err(crate::profile::msg(
            "根目录必须是已存在的绝对目录",
            "A root must be an existing absolute directory",
            "ルートは存在する絶対パスのディレクトリでなければなりません",
            "루트는 존재하는 절대 경로 디렉터리여야 합니다",
        ));
    }
    let live_network = is_network_path(path);
    let preserved_network = is_preserved_network_path(path, saved, known_network_aliases);
    let is_network = live_network || known_network || preserved_network;
    if is_network && development_home.is_some() {
        return Err(crate::profile::msg(
            "开发模式只允许开放独立开发数据目录内的测试文件夹",
            "Development mode may only share test folders inside the separate development data directory",
            "開発モードでは、個別の開発データディレクトリ内のテストフォルダーのみ共有できます",
            "개발 모드에서는 별도의 개발 데이터 디렉터리 안에 있는 테스트 폴더만 공유할 수 있습니다",
        ));
    }
    if protected_path(path, protected) {
        return Err(ERR_PROTECTED.to_string());
    }
    if is_network && (allow_offline_network || preserved_network) {
        // Keep offline/unreachable or unmounted network roots non-blocking at startup
        // and when editing unrelated local folders; live access stays fail-closed until
        // the path resolves to a real network mount again. Never let a known network root
        // fall through into ordinary local directory validation (which could silently
        // downgrade a same-name local directory into a local authorized root).
        return Ok(());
    }
    if known_network && !live_network {
        return Err(crate::profile::msg(
            "该路径曾登记为网络共享，但当前不是有效的网络挂载卷；如需改作本地目录，请先移除再重新添加",
            "This path was saved as a network share but is not currently a valid network mount; remove and re-add it explicitly to authorize it as a local folder",
            "このパスはネットワーク共有として登録されていますが、現在は有効なネットワークマウントではありません。ローカルフォルダーとして許可するには一度削除してから追加し直してください",
            "이 경로는 네트워크 공유로 저장되었지만 현재 유효한 네트워크 마운트가 아닙니다. 로컬 폴더로 허용하려면 먼저 제거한 뒤 다시 추가하세요",
        ));
    }
    if !path.is_dir() {
        return Err(if is_network {
            crate::profile::msg(
                "无法访问网络文件夹，请确认共享在线且当前账户有权访问",
                "Could not access the network folder; check that the share is online and accessible to this account",
                "ネットワークフォルダーにアクセスできませんでした。共有がオンラインで現在のアカウントからアクセス可能か確認してください",
                "네트워크 폴더에 접근할 수 없습니다. 공유가 온라인 상태이고 현재 계정에 접근 권한이 있는지 확인하세요",
            )
        } else {
            crate::profile::msg(
                "根目录必须是已存在的绝对目录",
                "A root must be an existing absolute directory",
                "ルートは存在する絶対パスのディレクトリでなければなりません",
                "루트는 존재하는 절대 경로 디렉터리여야 합니다",
            )
        });
    }
    if is_network {
        reject_network_root_reparse(path)?;
    } else {
        reject_reparse_ancestors(path)?;
    }
    let real = std::fs::canonicalize(path).map_err(|_| {
        crate::profile::msg(
            "无法访问目录",
            "Could not access the directory",
            "ディレクトリにアクセスできませんでした",
            "디렉터리에 접근할 수 없습니다",
        )
    })?;
    if is_drive_root(&real) {
        return Err(crate::profile::msg(
            "盘符根目录需要通过管理本机磁盘授权",
            "A drive root requires authorization through Manage local disks",
            "ドライブルートには「ローカルディスクの管理」による認可が必要です",
            "드라이브 루트에는 '로컬 디스크 관리'를 통한 권한 부여가 필요합니다",
        ));
    }
    if protected_path(&real, protected) {
        return Err(ERR_PROTECTED.to_string());
    }
    if development_home.is_some_and(|home| !within(&real, home)) {
        return Err(crate::profile::msg(
            "开发模式只允许开放独立开发数据目录内的测试文件夹",
            "Development mode may only share test folders inside the separate development data directory",
            "開発モードでは、個別の開発データディレクトリ内のテストフォルダーのみ共有できます",
            "개발 모드에서는 별도의 개발 데이터 디렉터리 안에 있는 테스트 폴더만 공유할 수 있습니다",
        ));
    }
    Ok(())
}

fn validate_network_root_entry(
    alias: &str,
    path: &Path,
    folder_roots: &BTreeMap<String, PathBuf>,
    protected: &[PathBuf],
    allow_offline_network: bool,
    saved: Option<&AccessPolicy>,
    known_network_aliases: Option<&BTreeSet<String>>,
) -> Result<(), String> {
    if !is_valid_root_alias(alias) {
        return Err(crate::profile::msg(
            "目录别名无效",
            "The folder alias is invalid",
            "フォルダーのエイリアスが無効です",
            "폴더 별칭이 올바르지 않습니다",
        ));
    }
    if valid_disk_alias(alias, false) || alias == "test-disk" || folder_roots.contains_key(alias) {
        return Err(crate::profile::msg(
            "网络目录别名与现有磁盘或文件夹冲突",
            "The network folder alias conflicts with an existing disk or folder",
            "ネットワークフォルダーのエイリアスが既存のディスクまたはフォルダーと競合しています",
            "네트워크 폴더 별칭이 기존 디스크 또는 폴더와 충돌합니다",
        ));
    }
    if !is_directory_path(path) {
        return Err(crate::profile::msg(
            "附加网络目录必须是有效的网络共享路径",
            "An additional network folder must be a valid network share path",
            "追加ネットワークフォルダーは有効なネットワーク共有パスである必要があります",
            "추가 네트워크 폴더는 유효한 네트워크 공유 경로여야 합니다",
        ));
    }
    if protected_path(path, protected) {
        return Err(ERR_PROTECTED.to_string());
    }
    if allow_offline_network || is_preserved_network_path(path, saved, known_network_aliases) {
        // Windows UNC shares remain recognizable by prefix even when offline.
        // On macOS, an unmounted `/Volumes/<Share>` disappears from `statfs`; if the path
        // currently exists on disk, still verify via `statfs` that it is not a local volume.
        #[cfg(target_os = "macos")]
        let offline_allowed = is_network_path(path) || !path.exists();
        #[cfg(not(target_os = "macos"))]
        let offline_allowed = is_network_path(path);
        if !offline_allowed {
            return Err(crate::profile::msg(
                "附加网络目录必须是有效的网络共享路径",
                "An additional network folder must be a valid network share path",
                "追加ネットワークフォルダーは有効なネットワーク共有パスである必要があります",
                "추가 네트워크 폴더는 유효한 네트워크 공유 경로여야 합니다",
            ));
        }
        return Ok(());
    }
    if !is_network_path(path) {
        return Err(crate::profile::msg(
            "附加网络目录必须是有效的网络共享路径",
            "An additional network folder must be a valid network share path",
            "追加ネットワークフォルダーは有効なネットワーク共有パスである必要があります",
            "추가 네트워크 폴더는 유효한 네트워크 공유 경로여야 합니다",
        ));
    }
    if !path.is_dir() {
        return Err(crate::profile::msg(
            "无法访问网络文件夹，请确认共享在线且当前账户有权访问",
            "Could not access the network folder; check that the share is online and accessible to this account",
            "ネットワークフォルダーにアクセスできませんでした。共有がオンラインで現在のアカウントからアクセス可能か確認してください",
            "네트워크 폴더에 접근할 수 없습니다. 공유가 온라인 상태이고 현재 계정에 접근 권한이 있는지 확인하세요",
        ));
    }
    reject_network_root_reparse(path)?;
    let real = std::fs::canonicalize(path).map_err(|_| {
        crate::profile::msg(
            "无法访问目录",
            "Could not access the directory",
            "ディレクトリにアクセスできませんでした",
            "디렉터리에 접근할 수 없습니다",
        )
    })?;
    if protected_path(&real, protected) {
        return Err(ERR_PROTECTED.to_string());
    }
    Ok(())
}

fn check_target(
    roots: &BTreeMap<String, PathBuf>,
    root: &Path,
    protected: &[PathBuf],
    alias: &str,
    relative: &str,
) -> Result<path_guard::Resolved, &'static str> {
    let mut resolved = path_guard::resolve(roots, alias, relative)?;
    let lexical = relative
        .split(['/', '\\'])
        .filter(|component| !component.is_empty() && *component != ".")
        .fold(root.to_path_buf(), |mut path, component| {
            path.push(component);
            path
        });
    if protected_path(&lexical, protected) || protected_path(&resolved.path, protected) {
        return Err(ERR_PROTECTED);
    }
    if is_network_path(root) {
        reject_network_target_reparse(root, &lexical)?;
    } else {
        reject_reparse_ancestors(&lexical)?;
    }
    resolved.reject_reparse = true;
    Ok(resolved)
}

/// A lexical, component-aware containment test for both absolute and canonical Windows paths.
/// Protected entries should also be canonicalized by the caller when they exist.
pub fn protected_path(candidate: &Path, protected: &[PathBuf]) -> bool {
    protected.iter().any(|path| within(candidate, path))
}

/// Canonicalize an existing path only if it has the same spelling after expanding DOS aliases.
pub(crate) fn canonicalize_direct(path: &Path) -> Option<PathBuf> {
    let canonical = std::fs::canonicalize(path).ok()?;
    let same = |spelling: &Path| within(spelling, &canonical) && within(&canonical, spelling);
    if same(path) {
        return Some(canonical);
    }
    #[cfg(windows)]
    if (if is_network_path(path) {
        reject_network_root_reparse(path)
    } else {
        reject_reparse_ancestors(path)
    })
    .is_ok()
        && long_path_spelling(path).is_some_and(|spelling| same(&spelling))
    {
        return Some(canonical);
    }
    #[cfg(target_os = "macos")]
    if reject_reparse_ancestors(path).is_ok()
        && macos_alias_spelling(path).is_some_and(|spelling| same(&spelling))
    {
        return Some(canonical);
    }
    None
}

/// The canonical spelling of a path that goes through one of macOS's
/// root-owned alias symlinks (/etc, /tmp, /var all point into /private).
/// Returns None for paths that do not start with one of those aliases.
#[cfg(target_os = "macos")]
pub(crate) fn macos_alias_spelling(path: &Path) -> Option<PathBuf> {
    for (alias, real) in [
        ("/etc", "/private/etc"),
        ("/tmp", "/private/tmp"),
        ("/var", "/private/var"),
    ] {
        if let Ok(rest) = path.strip_prefix(alias) {
            return Some(PathBuf::from(real).join(rest));
        }
    }
    None
}

#[cfg(windows)]
pub(crate) fn long_path_spelling(path: &Path) -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Storage::FileSystem::GetLongPathNameW;

    // This expands DOS short names without substituting the target of a junction or symlink.
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut output = vec![0u16; 512];
    loop {
        // Both buffers are valid UTF-16 storage, with a NUL terminator on the input.
        let len =
            unsafe { GetLongPathNameW(path.as_ptr(), output.as_mut_ptr(), output.len() as u32) }
                as usize;
        if len == 0 {
            return None;
        }
        if len < output.len() {
            return Some(OsString::from_wide(&output[..len]).into());
        }
        output.resize(len + 1, 0);
    }
}

/// macOS `<sys/mount.h>` `MNT_LOCAL` flag (`0x0000_1000`).
#[cfg(any(target_os = "macos", test))]
pub(crate) const MACOS_MNT_LOCAL: u32 = 0x0000_1000;

/// 纯逻辑判定：根据 macOS `statfs.f_fstypename` 与 `f_flags` 判断挂载卷是否为网络文件系统。
/// - 明确识别 `smbfs` / `nfs` / `afpfs` / `webdav` / `cifs` / `ftp` / `ncpfs` / `sshfs` / `davfs` / `acfs` / `cvfs`；
/// - 带 `MNT_LOCAL` 的卷一律视为本机卷（APFS / HFS+ / ExFAT / MSDOS / NTFS 等）；
/// - 其余无 `MNT_LOCAL` 标志但非已知本地虚拟/FUSE 文件系统的卷保守判为网络卷。
#[cfg(any(target_os = "macos", test))]
pub(crate) fn is_macos_network_fstype(fstype: &str, flags: u32) -> bool {
    let lower = fstype.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    if matches!(
        lower.as_str(),
        "smbfs"
            | "nfs"
            | "afpfs"
            | "webdav"
            | "cifs"
            | "ftp"
            | "ncpfs"
            | "sshfs"
            | "davfs"
            | "acfs"
            | "cvfs"
    ) {
        return true;
    }
    if flags & MACOS_MNT_LOCAL != 0 {
        return false;
    }
    !matches!(
        lower.as_str(),
        "devfs"
            | "autofs"
            | "volfs"
            | "fdesc"
            | "nullfs"
            | "synthfs"
            | "lifs"
            | "tmpfs"
            | "apfs"
            | "hfs"
            | "exfat"
            | "msdos"
            | "ntfs"
            | "udf"
            | "cd9660"
            | "macfuse"
            | "osxfuse"
            | "fusefs"
            | "fuse-t"
    )
}

#[cfg(target_os = "macos")]
fn statfs_probe_path(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let mut current = path;
    loop {
        if current.exists() {
            return Some(current.to_path_buf());
        }
        let parent = current.parent()?;
        // Never fall back across `/Volumes` or `/` onto the local root volume,
        // otherwise an unmounted `/Volumes/MyNAS/sub` would be misclassified as local APFS.
        if parent == Path::new("/") || parent == Path::new("/Volumes") {
            return None;
        }
        current = parent;
    }
}

#[cfg(windows)]
pub(crate) fn is_network_path(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    matches!(
        path.components().next(),
        Some(Component::Prefix(value))
            if matches!(value.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..))
    )
}

#[cfg(target_os = "macos")]
pub(crate) fn is_network_path(path: &Path) -> bool {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let Some(probe) = statfs_probe_path(path) else {
        return false;
    };
    let Ok(c_path) = CString::new(probe.as_os_str().as_bytes()) else {
        return false;
    };
    let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statfs(c_path.as_ptr(), &mut stat) };
    if rc != 0 {
        return false;
    }
    let bytes: Vec<u8> = stat
        .f_fstypename
        .iter()
        .take_while(|&&ch| ch != 0)
        .map(|&ch| ch as u8)
        .collect();
    let fstype = String::from_utf8_lossy(&bytes);
    is_macos_network_fstype(&fstype, stat.f_flags)
}

#[cfg(all(not(windows), not(target_os = "macos")))]
pub(crate) fn is_network_path(_path: &Path) -> bool {
    false
}

/// Convert a Windows mapped network drive (e.g. `Z:\sub`) or verbatim UNC path
/// (`\\?\UNC\host\share\sub`) into a clean canonical UNC path (`\\host\share\sub`).
/// Local paths and non-Windows paths are returned unchanged.
#[cfg(windows)]
pub(crate) fn normalize_network_root(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{}", rest.trim_end_matches('\\')));
    }
    if is_network_path(path) {
        let trimmed = raw.trim_end_matches(['\\', '/']);
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
        return path.to_path_buf();
    }
    if let Ok(canon) = std::fs::canonicalize(path) {
        let canon_str = canon.to_string_lossy();
        if let Some(rest) = canon_str.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{}", rest.trim_end_matches('\\')));
        }
    }
    path.to_path_buf()
}

#[cfg(target_os = "macos")]
pub(crate) fn normalize_network_root(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim_end_matches('/');
    if trimmed.is_empty() {
        PathBuf::from("/")
    } else {
        PathBuf::from(trimmed)
    }
}

#[cfg(all(not(windows), not(target_os = "macos")))]
pub(crate) fn normalize_network_root(path: &Path) -> PathBuf {
    path.to_path_buf()
}

#[cfg(windows)]
pub(crate) fn same_windows_path(lhs: &Path, rhs: &Path) -> bool {
    within(lhs, rhs) && within(rhs, lhs)
}

#[cfg(not(windows))]
pub(crate) fn within(candidate: &Path, root: &Path) -> bool {
    candidate.starts_with(root)
}

#[cfg(windows)]
pub(crate) fn within(candidate: &Path, root: &Path) -> bool {
    use std::ffi::OsStr;
    use std::path::{Component, Prefix};

    fn eq_name(lhs: &OsStr, rhs: &OsStr) -> bool {
        lhs == rhs || lhs.to_string_lossy().to_uppercase() == rhs.to_string_lossy().to_uppercase()
    }

    let mut candidate = candidate.components();
    root.components()
        .all(|part| match (candidate.next(), part) {
            (Some(Component::Prefix(lhs)), Component::Prefix(rhs)) => {
                match (lhs.kind(), rhs.kind()) {
                    (
                        Prefix::Disk(lhs) | Prefix::VerbatimDisk(lhs),
                        Prefix::Disk(rhs) | Prefix::VerbatimDisk(rhs),
                    ) => lhs.eq_ignore_ascii_case(&rhs),
                    (
                        Prefix::UNC(lhs_host, lhs_share) | Prefix::VerbatimUNC(lhs_host, lhs_share),
                        Prefix::UNC(rhs_host, rhs_share) | Prefix::VerbatimUNC(rhs_host, rhs_share),
                    ) => eq_name(lhs_host, rhs_host) && eq_name(lhs_share, rhs_share),
                    _ => lhs == rhs,
                }
            }
            (Some(Component::Normal(lhs)), Component::Normal(rhs)) => eq_name(lhs, rhs),
            (Some(lhs), rhs) => lhs == rhs,
            (None, _) => false,
        })
}

fn is_directory_path(path: &Path) -> bool {
    if path
        .components()
        .any(|component| component == std::path::Component::ParentDir)
    {
        return false;
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        match path.components().next() {
            Some(Component::Prefix(value)) => match value.kind() {
                Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
                    !server.is_empty() && !share.is_empty()
                }
                Prefix::Disk(_) | Prefix::VerbatimDisk(_) => path.is_absolute(),
                _ => false,
            },
            _ => false,
        }
    }
    #[cfg(not(windows))]
    {
        path.is_absolute()
    }
}

pub(crate) fn is_drive_root(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let mut parts = path.components();
        matches!(parts.next(), Some(Component::Prefix(value))
            if matches!(value.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
            && parts.next() == Some(Component::RootDir)
            && parts.next().is_none()
    }
    #[cfg(not(windows))]
    {
        path == Path::new("/")
    }
}

pub(crate) fn reject_reparse_ancestors(path: &Path) -> Result<(), &'static str> {
    for ancestor in path.ancestors().take_while(|path| path.is_absolute()) {
        // macOS keeps /etc, /tmp and /var as root-owned symlinks into
        // /private, and almost every real path (the temp dir included)
        // passes through one of them. Exempt exactly those OS aliases;
        // any other symlink ancestor is still rejected.
        #[cfg(target_os = "macos")]
        if matches!(ancestor.to_str(), Some("/etc" | "/tmp" | "/var")) {
            continue;
        }
        match ancestor.symlink_metadata() {
            Ok(metadata) if is_reparse(&metadata) => return Err(ERR_REPARSE),
            Ok(_) => (),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(_) => return Err(path_guard::ERR_INVALID),
        }
    }
    Ok(())
}

/// For UNC roots, the user may have access to `\\host\share\sub` while the parent
/// share root `\\host\share` denies metadata queries (common on corporate Windows
/// shares). Check the root itself strictly, and tolerate PermissionDenied only on
/// strict ancestors above the authorized root.
pub(crate) fn reject_network_root_reparse(root: &Path) -> Result<(), &'static str> {
    match root.symlink_metadata() {
        Ok(metadata) if is_reparse(&metadata) => return Err(ERR_REPARSE),
        Ok(_) => (),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(path_guard::ERR_ROOT_UNAVAILABLE);
        }
        Err(_) => return Err(path_guard::ERR_ROOT_UNAVAILABLE),
    }
    for ancestor in root
        .ancestors()
        .skip(1)
        .take_while(|path| path.is_absolute())
    {
        #[cfg(target_os = "macos")]
        if matches!(ancestor.to_str(), Some("/etc" | "/tmp" | "/var")) {
            continue;
        }
        match ancestor.symlink_metadata() {
            Ok(metadata) if is_reparse(&metadata) => return Err(ERR_REPARSE),
            Ok(_) => (),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
                ) => {}
            Err(_) => return Err(path_guard::ERR_ROOT_UNAVAILABLE),
        }
    }
    Ok(())
}

/// Check every component from `target` up to `root` strictly (never bypassing reparse
/// checks inside the authorized subtree), while using `reject_network_root_reparse`
/// for `root` and any ancestors above it.
pub(crate) fn reject_network_target_reparse(
    root: &Path,
    target: &Path,
) -> Result<(), &'static str> {
    for ancestor in target.ancestors().take_while(|path| path.is_absolute()) {
        if within(root, ancestor) && within(ancestor, root) {
            return reject_network_root_reparse(root);
        }
        match ancestor.symlink_metadata() {
            Ok(metadata) if is_reparse(&metadata) => return Err(ERR_REPARSE),
            Ok(_) => (),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(_) => return Err(path_guard::ERR_INVALID),
        }
    }
    reject_network_root_reparse(root)
}

pub fn is_reparse(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

#[cfg(windows)]
pub fn fixed_local_roots() -> BTreeMap<String, PathBuf> {
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    use windows_sys::Win32::System::WindowsProgramming::DRIVE_FIXED;

    // SAFETY: GetLogicalDrives accepts no arguments and returns a volume bitmask.
    let drives = unsafe { GetLogicalDrives() };
    let mut roots = BTreeMap::new();
    for (slot, letter) in (b'A'..=b'Z').enumerate() {
        if drives & (1 << slot) == 0 {
            continue;
        }
        let wide = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
        // SAFETY: wide is a live, null-terminated UTF-16 root path.
        if unsafe { GetDriveTypeW(wide.as_ptr()) } == DRIVE_FIXED {
            let path = PathBuf::from(format!("{}:\\", char::from(letter)));
            // A drive letter mapped to a subdirectory is not a separate fixed volume.
            if std::fs::canonicalize(&path)
                .is_ok_and(|real| is_drive_root(&real) && within(&real, &path))
            {
                roots.insert(
                    format!("drive-{}", char::from(letter.to_ascii_lowercase())),
                    path,
                );
            }
        }
    }
    roots
}

fn valid_disk_alias(alias: &str, development: bool) -> bool {
    if development {
        return alias == "test-disk";
    }
    alias == UNIX_ROOT_ALIAS
        || alias
            .strip_prefix("drive-")
            .is_some_and(|letter| letter.len() == 1 && letter.as_bytes()[0].is_ascii_lowercase())
}

#[cfg(not(windows))]
pub fn fixed_local_roots() -> BTreeMap<String, PathBuf> {
    let root = PathBuf::from("/");
    if root.is_dir() {
        BTreeMap::from([(UNIX_ROOT_ALIAS.to_owned(), root)])
    } else {
        BTreeMap::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_disks_limit_search_read_and_write() {
        let home =
            std::env::temp_dir().join(format!("muse-disks-{}", super::super::token::generate()));
        let first = home.join("first");
        let second = home.join("second");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        let roots = BTreeMap::from([("drive-c".into(), first), ("drive-e".into(), second)]);
        let mut policy = AccessPolicy {
            mode: ScopeMode::Full,
            search: GrantScope::AllLocal,
            read: GrantScope::AllLocal,
            write: GrantScope::AllLocal,
            ..Default::default()
        };
        assert!(
            !serde_json::to_value(&policy)
                .unwrap()
                .as_object()
                .unwrap()
                .contains_key("disks")
        );
        assert_eq!(
            policy.roots_for(Operation::Search, &roots).unwrap().len(),
            2
        );
        policy.disks = Some(["drive-e".into()].into());
        assert!(policy.validate(&[], None).is_ok());
        let mut policy: AccessPolicy =
            serde_json::from_value(serde_json::to_value(policy).unwrap()).unwrap();
        for operation in [Operation::Search, Operation::Read, Operation::Write] {
            let granted = policy.roots_for(operation, &roots).unwrap();
            assert_eq!(
                granted.keys().map(String::as_str).collect::<Vec<_>>(),
                ["drive-e"]
            );
            assert!(
                policy
                    .resolve(operation, &roots, &[], "drive-e", "")
                    .is_ok()
            );
            assert_eq!(
                policy.resolve(operation, &roots, &[], "drive-c", ""),
                Err(ERR_NOT_AUTHORIZED)
            );
        }
        policy.write = GrantScope::Off;
        assert!(policy.validate(&[], None).is_ok());
        assert!(policy.roots_for(Operation::Write, &roots).is_none());
        assert_eq!(
            policy.resolve(Operation::Read, &roots, &[], "drive-c", ""),
            Err(ERR_NOT_AUTHORIZED)
        );
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn full_search_does_not_grant_full_read_or_write() {
        let home =
            std::env::temp_dir().join(format!("muse-access-{}", super::super::token::generate()));
        let shared = home.join("shared");
        let protected = home.join("protected");
        std::fs::create_dir_all(&shared).unwrap();
        std::fs::create_dir_all(&protected).unwrap();
        let policy = AccessPolicy {
            mode: ScopeMode::Full,
            roots: BTreeMap::from([("shared".into(), shared.clone())]),
            network_roots: BTreeMap::new(),
            folder_grants: None,
            disks: None,
            search: GrantScope::AllLocal,
            read: GrantScope::Folders,
            write: GrantScope::Off,
        };
        let full = BTreeMap::from([("drive-q".into(), home.clone())]);
        let denied = [protected];
        assert!(policy.validate(&denied, Some(&home)).is_ok());
        assert!(
            policy
                .resolve(Operation::Search, &full, &denied, "drive-q", "shared")
                .is_ok()
        );
        assert_eq!(
            policy.resolve(
                Operation::Search,
                &full,
                &denied,
                "drive-q",
                "protected/missing"
            ),
            Err(ERR_PROTECTED)
        );
        assert_eq!(
            policy.resolve(Operation::Read, &full, &denied, "drive-q", "shared"),
            Err(path_guard::ERR_UNKNOWN_ROOT)
        );
        assert!(
            policy
                .resolve(Operation::Read, &full, &denied, "shared", "")
                .is_ok()
        );
        assert_eq!(
            policy.resolve(Operation::Write, &full, &denied, "shared", "new.txt"),
            Err(ERR_NOT_AUTHORIZED)
        );
        assert_eq!(
            policy.resolve(Operation::Search, &full, &denied, "drive-q", "../outside"),
            Err(path_guard::ERR_ESCAPE)
        );
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn folder_grants_filter_each_operation_independently() {
        let home =
            std::env::temp_dir().join(format!("muse-access-{}", super::super::token::generate()));
        let input = home.join("input");
        let output = home.join("output");
        std::fs::create_dir_all(&input).unwrap();
        std::fs::create_dir_all(&output).unwrap();
        let mut policy = AccessPolicy {
            mode: ScopeMode::Folders,
            disks: None,
            roots: BTreeMap::from([
                ("input".into(), input.clone()),
                ("output".into(), output.clone()),
            ]),
            network_roots: BTreeMap::new(),
            folder_grants: Some(BTreeMap::from([
                (
                    "input".into(),
                    FolderGrant {
                        search: true,
                        read: true,
                        write: false,
                    },
                ),
                (
                    "output".into(),
                    FolderGrant {
                        search: false,
                        read: false,
                        write: true,
                    },
                ),
            ])),
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
        };
        let volumes = BTreeMap::new();
        assert!(policy.validate(&[], Some(&home)).is_ok());
        assert_eq!(
            policy.roots_for(Operation::Search, &volumes),
            Some(BTreeMap::from([("input".into(), input.clone())]))
        );
        assert_eq!(
            policy.roots_for(Operation::Write, &volumes),
            Some(BTreeMap::from([("output".into(), output.clone())]))
        );
        assert_eq!(
            policy.resolve(Operation::Write, &volumes, &[], "input", "denied.txt"),
            Err(ERR_NOT_AUTHORIZED)
        );
        assert!(
            policy
                .resolve(Operation::Write, &volumes, &[], "output", "allowed.txt")
                .is_ok()
        );
        assert_eq!(
            policy.resolve(Operation::Read, &volumes, &[], "output", "allowed.txt"),
            Err(ERR_NOT_AUTHORIZED)
        );
        policy.folder_grants.as_mut().unwrap().remove("output");
        assert!(policy.validate(&[], Some(&home)).is_err());
        assert!(!policy.permits_folder("output", Operation::Write));
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn legacy_access_does_not_grant_search_implicitly() {
        let config = BridgeConfig {
            port: 18790,
            exec_concurrency_limit: crate::core::config::DEFAULT_EXEC_CONCURRENCY_LIMIT,
            exec_memory_limit_mb: None,
            read_only: true,
            roots: BTreeMap::from([("selected".into(), PathBuf::from("selected"))]),
        };
        let policy = AccessPolicy::from_legacy(&config);
        assert_eq!(policy.mode, ScopeMode::Folders);
        assert_eq!(policy.search, GrantScope::Off);
        assert_eq!(policy.read, GrantScope::Folders);
        assert_eq!(policy.write, GrantScope::Off);
        let old_shape = serde_json::to_value(&policy).unwrap();
        assert!(old_shape.get("folder_grants").is_none());
        assert_eq!(
            serde_json::from_value::<AccessPolicy>(old_shape).unwrap(),
            policy
        );
    }

    #[cfg(windows)]
    #[test]
    fn protects_drive_paths_across_prefix_and_case_variants() {
        let protected = [PathBuf::from(r"C:\Users\Agent\.muse-bridge")];
        assert!(protected_path(
            Path::new(r"\\?\c:\USERS\agent\.MUSE-BRIDGE\token"),
            &protected
        ));
        assert!(!protected_path(
            Path::new(r"C:\Users\Agent\.muse-bridge-copy\token"),
            &protected
        ));
    }

    #[test]
    fn disk_alias_validation_accepts_unix_root_and_drive_letters() {
        let mut policy = AccessPolicy {
            mode: ScopeMode::Full,
            search: GrantScope::AllLocal,
            read: GrantScope::AllLocal,
            write: GrantScope::AllLocal,
            ..Default::default()
        };
        for valid in [UNIX_ROOT_ALIAS, "drive-c", "drive-z"] {
            policy.disks = Some([valid.to_owned()].into());
            assert!(policy.validate(&[], None).is_ok(), "should accept {valid}");
        }
        for invalid in ["", "drive-", "drive-1", "drive-cc", "test-disk", "../root"] {
            policy.disks = Some([invalid.to_owned()].into());
            assert!(
                policy.validate(&[], None).is_err(),
                "should reject {invalid}"
            );
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn unix_fixed_local_roots_exposes_root_and_resolves_paths() {
        let roots = fixed_local_roots();
        assert_eq!(
            roots,
            BTreeMap::from([(UNIX_ROOT_ALIAS.to_owned(), PathBuf::from("/"))])
        );

        let home = std::env::temp_dir().join(format!(
            "muse-unix-root-{}",
            super::super::token::generate()
        ));
        std::fs::create_dir_all(&home).unwrap();
        let canonical_home = std::fs::canonicalize(&home).unwrap();
        let protected_dir = canonical_home.join("secret");
        std::fs::create_dir_all(&protected_dir).unwrap();
        let relative = canonical_home
            .strip_prefix("/")
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();

        let policy = AccessPolicy {
            mode: ScopeMode::Full,
            disks: Some([UNIX_ROOT_ALIAS.to_owned()].into()),
            search: GrantScope::AllLocal,
            read: GrantScope::AllLocal,
            write: GrantScope::AllLocal,
            ..Default::default()
        };
        assert!(policy.validate(&[], None).is_ok());
        assert_eq!(
            policy
                .resolve(
                    Operation::Read,
                    &roots,
                    std::slice::from_ref(&protected_dir),
                    UNIX_ROOT_ALIAS,
                    &relative,
                )
                .unwrap(),
            canonical_home
        );
        assert_eq!(
            policy.resolve(
                Operation::Read,
                &roots,
                std::slice::from_ref(&protected_dir),
                UNIX_ROOT_ALIAS,
                &format!("{relative}/secret/token"),
            ),
            Err(ERR_PROTECTED)
        );
        assert_eq!(
            policy.resolve(
                Operation::Read,
                &roots,
                std::slice::from_ref(&protected_dir),
                UNIX_ROOT_ALIAS,
                "../etc/passwd",
            ),
            Err(path_guard::ERR_ESCAPE)
        );
        std::fs::remove_dir_all(home).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn unc_network_paths_normalize_and_allow_offline_load_without_blocking_local_roots() {
        let unc = Path::new(r"\\Obmen\Новый обмен\ЗАЯВКИ В ПРОИЗВОДСТВО");
        let verbatim_unc = Path::new(r"\\?\UNC\Obmen\Новый обмен\ЗАЯВКИ В ПРОИЗВОДСТВО\");
        let uppercase_unc = Path::new(r"\\?\UNC\OBMEN\Новый обмен\ЗАЯВКИ В ПРОИЗВОДСТВО");
        let bare_share = Path::new(r"\\NAS\SharedFolder");
        let bare_share_slash = Path::new(r"\\NAS\SharedFolder\");
        assert!(is_network_path(unc));
        assert!(is_network_path(verbatim_unc));
        assert!(is_network_path(bare_share));
        assert!(is_directory_path(bare_share));
        assert!(is_directory_path(bare_share_slash));
        assert_eq!(normalize_network_root(bare_share_slash), bare_share);
        assert!(within(
            Path::new(r"\\nas\sharedfolder\docs\a.txt"),
            bare_share
        ));
        assert!(!is_network_path(Path::new(r"C:\Projects")));
        assert_eq!(normalize_network_root(verbatim_unc), unc);
        assert!(same_windows_path(unc, uppercase_unc));

        let home = std::env::temp_dir().join(format!(
            "muse-unc-policy-{}",
            super::super::token::generate()
        ));
        let local_a = home.join("local-a");
        let local_b = home.join("local-b");
        std::fs::create_dir_all(&local_a).unwrap();
        std::fs::create_dir_all(&local_b).unwrap();

        let offline_unc = PathBuf::from(r"\\192.0.2.1\offline-share\ЗАЯВКИ В ПРОИЗВОДСТВО");
        let policy = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: BTreeMap::from([
                ("local-a".into(), local_a.clone()),
                ("orders".into(), offline_unc.clone()),
            ]),
            network_roots: BTreeMap::new(),
            folder_grants: None,
            disks: None,
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
        };
        // Startup load must skip synchronous SMB probing for UNC roots.
        let started = std::time::Instant::now();
        assert!(policy.validate_loaded(&[], None).is_ok());
        assert!(started.elapsed() < std::time::Duration::from_secs(1));

        // Development mode still forbids UNC roots even during load.
        assert!(policy.validate_loaded(&[], Some(&home)).is_err());

        // Adding another local folder while keeping an already-saved offline UNC root succeeds.
        let mut edited = policy.clone();
        edited.roots.insert("local-b".into(), local_b);
        let started_edit = std::time::Instant::now();
        assert!(edited.validate_with_saved(&[], None, Some(&policy)).is_ok());
        assert!(started_edit.elapsed() < std::time::Duration::from_secs(1));

        let _ = std::fs::remove_dir_all(home);
    }

    #[cfg(windows)]
    #[test]
    fn full_mode_merges_additional_network_roots_and_rejects_alias_conflicts() {
        let home =
            std::env::temp_dir().join(format!("muse-full-unc-{}", super::super::token::generate()));
        let disk_c = home.join("disk-c");
        let disk_d = home.join("disk-d");
        std::fs::create_dir_all(&disk_c).unwrap();
        std::fs::create_dir_all(&disk_d).unwrap();
        let local = BTreeMap::from([
            ("drive-c".into(), disk_c.clone()),
            ("drive-d".into(), disk_d.clone()),
        ]);
        let unc = PathBuf::from(r"\\192.0.2.1\share\Orders");

        let mut policy = AccessPolicy {
            mode: ScopeMode::Full,
            roots: BTreeMap::new(),
            network_roots: BTreeMap::from([("orders".into(), unc.clone())]),
            folder_grants: None,
            disks: Some(["drive-d".into()].into()),
            search: GrantScope::AllLocal,
            read: GrantScope::AllLocal,
            write: GrantScope::AllLocal,
        };
        assert!(policy.validate_loaded(&[], None).is_ok());
        assert!(policy.validate_loaded(&[], Some(&home)).is_err());

        let granted = policy.roots_for(Operation::Read, &local).unwrap();
        assert_eq!(
            granted.keys().map(String::as_str).collect::<Vec<_>>(),
            vec!["drive-d", "orders"]
        );
        assert!(
            policy
                .resolve(Operation::Read, &local, &[], "drive-d", "")
                .is_ok()
        );
        assert_eq!(
            policy.resolve(Operation::Read, &local, &[], "drive-c", ""),
            Err(ERR_NOT_AUTHORIZED)
        );
        assert_eq!(
            policy
                .resolve_file(Operation::Read, &local, &[], "orders", "doc.docx")
                .err(),
            Some(path_guard::ERR_ROOT_UNAVAILABLE)
        );

        // Disk alias collision is rejected.
        let mut conflicting = policy.clone();
        conflicting.network_roots = BTreeMap::from([("drive-c".into(), unc.clone())]);
        assert!(conflicting.validate_loaded(&[], None).is_err());

        // Non-UNC path under network_roots is rejected.
        let mut non_unc = policy.clone();
        non_unc.network_roots = BTreeMap::from([("local".into(), disk_c)]);
        assert!(non_unc.validate_loaded(&[], None).is_err());

        // Folders mode rejects network_roots.
        policy.mode = ScopeMode::Folders;
        policy.disks = None;
        policy.search = GrantScope::Folders;
        policy.read = GrantScope::Folders;
        policy.write = GrantScope::Folders;
        assert!(policy.validate_loaded(&[], None).is_err());

        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn sanitize_loaded_isolates_stale_and_drive_roots_but_fails_closed_on_protected() {
        let home =
            std::env::temp_dir().join(format!("muse-sanitize-{}", super::super::token::generate()));
        let valid_dir = home.join("valid");
        let missing_dir = home.join("missing");
        let protected_dir = home.join("secret");
        std::fs::create_dir_all(&valid_dir).unwrap();
        std::fs::create_dir_all(&protected_dir).unwrap();

        let mut policy = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: BTreeMap::from([
                ("valid".into(), valid_dir.clone()),
                ("stale".into(), missing_dir),
            ]),
            network_roots: BTreeMap::new(),
            folder_grants: Some(BTreeMap::from([
                (
                    "valid".into(),
                    FolderGrant {
                        search: true,
                        read: true,
                        write: true,
                    },
                ),
                (
                    "stale".into(),
                    FolderGrant {
                        search: true,
                        read: true,
                        write: false,
                    },
                ),
            ])),
            disks: None,
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
        };
        let removed = policy
            .sanitize_loaded(&[protected_dir.clone()], None)
            .unwrap();
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].alias, "stale");
        assert!(policy.roots.contains_key("valid"));
        assert!(!policy.roots.contains_key("stale"));
        assert!(!policy.folder_grants.as_ref().unwrap().contains_key("stale"));

        // Full mode isolates a bad network_roots entry while keeping valid local disks.
        let mut full_with_bad_net = AccessPolicy {
            mode: ScopeMode::Full,
            roots: BTreeMap::new(),
            network_roots: BTreeMap::from([("bad".into(), home.join("valid"))]),
            folder_grants: None,
            disks: Some(["drive-c".into()].into()),
            search: GrantScope::AllLocal,
            read: GrantScope::AllLocal,
            write: GrantScope::AllLocal,
        };
        let removed_net = full_with_bad_net
            .sanitize_loaded(&[protected_dir.clone()], None)
            .unwrap();
        assert_eq!(removed_net.len(), 1);
        assert_eq!(removed_net[0].alias, "bad");
        assert!(full_with_bad_net.network_roots.is_empty());

        // Protected path must still fail closed rather than silently dropping.
        let mut with_protected = AccessPolicy {
            mode: ScopeMode::Folders,
            roots: BTreeMap::from([
                ("valid".into(), valid_dir),
                ("secret".into(), protected_dir.clone()),
            ]),
            network_roots: BTreeMap::new(),
            folder_grants: None,
            disks: None,
            search: GrantScope::Folders,
            read: GrantScope::Folders,
            write: GrantScope::Folders,
        };
        assert_eq!(
            with_protected.sanitize_loaded(&[protected_dir], None),
            Err(ERR_PROTECTED.to_string())
        );

        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn macos_network_fstype_distinguishes_remote_shares_from_local_volumes() {
        for remote in ["smbfs", "SMBFS", "nfs", "afpfs", "webdav", "cifs", "sshfs"] {
            assert!(
                is_macos_network_fstype(remote, 0),
                "expected {remote} to be classified as network volume"
            );
            // Even if flags carry MNT_LOCAL unexpectedly, explicit network fstypes stay remote.
            assert!(is_macos_network_fstype(remote, MACOS_MNT_LOCAL));
        }
        for local in ["apfs", "hfs", "exfat", "msdos", "ntfs"] {
            assert!(
                !is_macos_network_fstype(local, MACOS_MNT_LOCAL),
                "expected local {local} to stay local"
            );
        }
        for virtual_or_local_fuse in ["devfs", "autofs", "volfs", "macfuse", "fuse-t"] {
            assert!(
                !is_macos_network_fstype(virtual_or_local_fuse, 0),
                "expected {virtual_or_local_fuse} not to be misclassified as network share"
            );
        }
        assert!(!is_macos_network_fstype("", 0));
        // Unknown non-local filesystem without MNT_LOCAL fails safe as network volume.
        assert!(is_macos_network_fstype("customnetfs", 0));
    }
}
