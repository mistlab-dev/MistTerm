//! 命令片段：统计、分类、标签、变量占位符

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::PathBuf;
use uuid::Uuid;

use super::session::SessionConfig;

const STARTER_FRAGMENTS_JSON: &str = include_str!("../../assets/starter_fragments.json");

/// Known starter snippet IDs embedded in `assets/starter_fragments.json`.
const STARTER_FRAGMENT_IDS: &[&str] = &[
    "384781c1-2ae5-44b4-ba69-e0cfcea999e4",
    "351fe9f9-41b1-4e01-a272-3566c41dccee",
    "a1b2c3d4-e5f6-7890-abcd-ef1234567890",
    "b2c3d4e5-f6a7-8901-bcde-f12345678901",
    "c3d4e5f6-a7b8-9012-cdef-123456789012",
    "bee657c6-b09f-4e9b-8869-7e2a04a6d9b6",
    "103494ee-6839-4755-8342-b80e391c8563",
    "d4e5f6a7-b8c9-0123-def0-234567890123",
    "e5f6a7b8-c9d0-1234-ef01-345678901234",
    "f6a7b8c9-d0e1-2345-f012-456789012345",
];

/// Tags that mark GUI/e2e automation leftovers (exact, case-insensitive).
const TEST_RESIDUE_TAGS: &[&str] = &["e2e", "gui-e2e", "gui-sc-test", "mist-e2e-test"];

/// Bare dangerous-SQL stubs used by gate/block e2e (exact command after trim / `;`).
/// Only applied together with the exact tag `test`, so user ops notes survive.
const DANGEROUS_SQL_TEST_CMDS: &[&str] = &[
    "drop database",
    "drop table",
    "truncate table",
    "truncate",
];

/// True when this snippet is an embedded starter / built-in example.
pub fn is_starter_fragment(frag: &FragmentStats) -> bool {
    if frag
        .tags
        .iter()
        .any(|t| t.eq_ignore_ascii_case("starter"))
    {
        return true;
    }
    STARTER_FRAGMENT_IDS.iter().any(|id| frag.id == *id)
}

/// Precise detector for e2e / GUI smoke leftovers that must never ship to users.
///
/// Keeps user-authored snippets that merely look similar. Matches:
/// - `gui-sc-test*` titles, `MIST_FRAG_SC_*` probe commands, exact e2e tags
/// - titles ending in `-block-test` (gate/block e2e naming, e.g. drop-database-block-test)
/// - exact tag `test` + bare dangerous-SQL stub command (DROP DATABASE / …)
/// - auto-recommended `cqls` residue (title+command both `cqls`, category `recommended`)
pub fn is_test_residue_fragment(frag: &FragmentStats) -> bool {
    let title = frag.title.trim();
    let title_l = title.to_ascii_lowercase();
    if title_l.starts_with("gui-sc-test") {
        return true;
    }
    // Gate/block e2e titles: `*-block-test` (e.g. drop-database-block-test).
    if title_l.ends_with("-block-test") {
        return true;
    }
    let cmd = frag.command.trim();
    let cmd_l = cmd.trim_end_matches(';').trim().to_ascii_lowercase();
    if cmd_l.contains("mist_frag_sc_") {
        return true;
    }
    if frag
        .tags
        .iter()
        .any(|t| TEST_RESIDUE_TAGS.iter().any(|k| t.eq_ignore_ascii_case(k)))
    {
        return true;
    }
    // Dangerous SQL probe left with the exact tag `test` (trial: DROP DATABASE).
    let has_exact_test_tag = frag
        .tags
        .iter()
        .any(|t| t.eq_ignore_ascii_case("test"));
    if has_exact_test_tag
        && DANGEROUS_SQL_TEST_CMDS
            .iter()
            .any(|stub| cmd_l == *stub)
    {
        return true;
    }
    // Trial feedback: auto-saved "cqls" + category "recommended".
    if title_l == "cqls"
        && cmd_l == "cqls"
        && frag.category.trim().eq_ignore_ascii_case("recommended")
    {
        return true;
    }
    false
}

/// 命令片段变量定义
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FragmentVariable {
    /// 变量名（对应 `<name>` 占位符）
    pub name: String,
    /// 变量描述（用于提示用户）
    pub description: String,
    /// 默认值
    pub default_value: Option<String>,
}

impl FragmentVariable {
    pub fn new(name: &str, description: &str) -> Self {
        Self {
            name: name.to_string(),
            description: description.to_string(),
            default_value: None,
        }
    }

    pub fn with_default(name: &str, description: &str, default: &str) -> Self {
        Self {
            name: name.to_string(),
            description: description.to_string(),
            default_value: Some(default.to_string()),
        }
    }
}

/// 单个命令片段的统计信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FragmentStats {
    /// 唯一标识符
    pub id: String,
    /// 显示标题（内置 starter 存中文；英文 UI 优先用 title_en / i18n 映射）
    pub title: String,
    /// 英文标题（可选；starter 与市场条目可带）
    #[serde(default)]
    pub title_en: Option<String>,
    /// 命令内容
    pub command: String,
    /// 分类
    pub category: String,
    /// 英文分类（可选）
    #[serde(default)]
    pub category_en: Option<String>,
    /// 标签（用于筛选与同步）
    #[serde(default)]
    pub tags: Vec<String>,
    /// 变量定义列表
    #[serde(default)]
    pub variables: Vec<FragmentVariable>,
    /// 使用次数
    pub usage_count: u32,
    /// 成功次数
    pub success_count: u32,
    /// 累计耗时（毫秒）
    pub total_time_ms: u64,
    /// 最后使用时间（Unix 时间戳）
    pub last_used: Option<i64>,
    /// 团队片段状态（published/draft/archived），个人片段始终为空
    #[serde(default)]
    pub source_status: String,
    /// 关联的文档（团队片段被哪些 MistDocs 文档引用）
    #[serde(default)]
    pub linked_docs: Vec<LinkedDoc>,
}

/// 兼容旧代码路径的类型别名（原「命令片段」模型）。
pub type CommandFragment = FragmentStats;

/// 片段被引用的文档信息（跨服务，来自 MistDocs 的 md_doc_fragments 关联）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LinkedDoc {
    pub document_id: String,
    #[serde(default)]
    pub title: String,
}

impl FragmentStats {
    /// 创建新的片段统计
    pub fn new(id: String, title: String, command: String, category: String) -> Self {
        Self {
            id,
            title,
            title_en: None,
            command,
            category,
            category_en: None,
            tags: Vec::new(),
            variables: Vec::new(),
            usage_count: 0,
            success_count: 0,
            total_time_ms: 0,
            last_used: None,
            source_status: String::new(),
            linked_docs: Vec::new(),
        }
    }

    /// 检查是否有需要用户输入的变量
    pub fn has_variables(&self) -> bool {
        !self.variables.is_empty()
    }

    /// 从命令中提取所有占位符名称
    pub fn extract_placeholders(&self) -> Vec<String> {
        list_placeholder_keys(&self.command)
    }

    /// 获取变量的默认值映射
    pub fn variable_defaults(&self) -> HashMap<String, String> {
        let mut map = HashMap::new();
        for var in &self.variables {
            if let Some(default) = &var.default_value {
                map.insert(var.name.clone(), default.clone());
            }
        }
        map
    }

    /// 应用变量值替换命令中的占位符
    pub fn apply_variables(&self, values: &HashMap<String, String>) -> String {
        let mut result = self.command.clone();
        for var in &self.variables {
            let placeholder = format!("<{}>", var.name);
            if let Some(value) = values.get(&var.name) {
                result = result.replace(&placeholder, value);
            }
        }
        result
    }

    /// 计算成功率
    pub fn success_rate(&self) -> f32 {
        if self.usage_count == 0 {
            0.0
        } else {
            (self.success_count as f32 / self.usage_count as f32) * 100.0
        }
    }

    /// 计算平均耗时（毫秒）
    pub fn avg_time_ms(&self) -> u32 {
        if self.usage_count == 0 {
            0
        } else {
            (self.total_time_ms / self.usage_count as u64) as u32
        }
    }

    /// 生成人类可读的统计字符串
    /// 格式: "{次数}次 · {成功率}%成功 · {耗时}s"
    pub fn human_readable(&self) -> String {
        let avg_ms = self.avg_time_ms();
        let time_str = if avg_ms >= 1000 {
            format!("{:.1}s", avg_ms as f32 / 1000.0)
        } else {
            format!("{}ms", avg_ms)
        };
        format!(
            "{}次 · {:.0}%成功 · {}",
            self.usage_count,
            self.success_rate(),
            time_str
        )
    }

    /// 记录一次使用
    pub fn record_usage(&mut self, success: bool, time_ms: u32) {
        self.usage_count += 1;
        if success {
            self.success_count += 1;
        }
        self.total_time_ms += time_ms as u64;
        self.last_used = Some(chrono::Utc::now().timestamp());
    }
}

/// 将 `<key>` 占位符替换为 `extras` 或当前会话上下文的值；未解析的占位符保持原样。
pub fn expand_command_template(
    template: &str,
    session: Option<&SessionConfig>,
    extras: &HashMap<String, String>,
) -> String {
    fn session_value(s: &SessionConfig, key: &str) -> Option<String> {
        match key {
            "host" | "hostname" => Some(s.host.clone()),
            "user" | "username" => Some(s.username.clone()),
            "port" => Some(s.port.to_string()),
            "session" | "session_name" => Some(s.name.clone()),
            _ => None,
        }
    }

    let mut out = String::with_capacity(template.len().saturating_mul(2));
    let mut rest = template;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        rest = &rest[open + 1..];
        let Some(close) = rest.find('>') else {
            out.push('<');
            out.push_str(rest);
            return out;
        };
        let key = rest[..close].trim();
        rest = &rest[close + 1..];
        let replacement = extras
            .get(key)
            .cloned()
            .or_else(|| session.and_then(|s| session_value(s, key)))
            .unwrap_or_else(|| format!("<{}>", key));
        out.push_str(&replacement);
    }
    out.push_str(rest);
    out
}

/// 将 `pairs` 中出现的 `<key>` 逐字替换为对应 `value`（与 UI 填写片段变量、`pending_fragment_vars` 行为一致）。
#[inline]
pub fn substitute_angle_placeholders(template: &str, pairs: &[(String, String)]) -> String {
    let mut output = template.to_string();
    for (key, value) in pairs {
        output = output.replace(&format!("<{}>", key), value);
    }
    output
}

/// UI 与片段库共用的展开顺序：**不得在整串上先于 Rhai 做 `<>` 字面替换**，否则会破坏 `{{ md5(<user>) }}`（会变成非法的 `md5(alice)` 标识符）。
/// 流程：在 `expand_rhai_blocks` 内部的 `{{ … }}` 里把 `<占位符>` 换成带引号的 Rhai 字面量（见 `fragment_expr::substitute_angle_placeholders_in_expr`）→ 会话/表单变量上下文求值；
/// 再对整条结果做 [`expand_command_template`]，展开 Rhai **之外**残留的 `<占位符>`（会话与 `extras`）。
pub fn expand_fragment_command_stages(
    template: &str,
    session: Option<&SessionConfig>,
    template_extras: &HashMap<String, String>,
) -> Result<String, String> {
    use super::fragment_expr::{expand_rhai_blocks, merge_rhai_context};
    let ctx = merge_rhai_context(session, template_extras);
    let after_rhai = expand_rhai_blocks(template, &ctx)?;
    Ok(expand_command_template(
        &after_rhai,
        session,
        template_extras,
    ))
}

/// 提取模板中的 `<占位符>` 名称（去重、保序）。`{{ … }}` 表达式内的内容不参与扫描，避免 `a < b` 等误匹配。
pub fn list_placeholder_keys(template: &str) -> Vec<String> {
    use super::fragment_expr::find_closing_double_brace;

    let mut seen = HashMap::<String, ()>::new();
    let mut order = Vec::new();
    let bytes = template.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'{' && bytes[i + 1] == b'{' {
            let open = i;
            if let Some(close) = find_closing_double_brace(template, open) {
                i = close + 2;
            } else {
                break;
            }
            continue;
        }
        if bytes[i] == b'<' {
            i += 1;
            let start = i;
            while i < bytes.len() && bytes[i] != b'>' {
                i += 1;
            }
            if i >= bytes.len() {
                break;
            }
            let key = template
                .get(start..i)
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            if !key.is_empty() && !seen.contains_key(&key) {
                seen.insert(key.clone(), ());
                order.push(key);
            }
            i += 1;
            continue;
        }
        i += 1;
    }
    order
}

/// 排序方式
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortBy {
    /// 按使用次数降序
    UsageCount,
    /// 按成功率降序
    SuccessRate,
    /// 按最后使用时间降序
    LastUsed,
    /// 按名称排序
    Name,
}

/// 判定片段是否被归档（服务端 `status = "archived"`）
///
/// 空字符串同样视为归档：客户端仅有「团队同步片段」会写入
/// `source_status`，本地孤立片段该字段为空，若按「非 published 即归档」
/// 处理会把本地片段整体压到底部，因此这里只认显式归档值。
pub fn is_archived_status(status: &str) -> bool {
    status.eq_ignore_ascii_case("archived")
}

/// 团队片段列表专用排序：先按选定的 `SortBy` 维度，再保证已归档项恒居末尾。
///
/// 排序本身稳定（slice::sort_by / sort_by_key 均为稳定排序），因此同一
/// 归档层级内仍保留调用方此前排好的相对次序，可用于任何 scope。
pub fn sort_fragments_with_archived_last(items: &mut [FragmentStats], sort_by: SortBy) {
    match sort_by {
        SortBy::UsageCount => items.sort_by_key(|f| std::cmp::Reverse(f.usage_count)),
        SortBy::SuccessRate => items.sort_by(|a, b| {
            b.success_rate()
                .partial_cmp(&a.success_rate())
                .unwrap_or(std::cmp::Ordering::Equal)
        }),
        SortBy::LastUsed => items.sort_by_key(|f| std::cmp::Reverse(f.last_used)),
        SortBy::Name => items.sort_by(|a, b| a.title.cmp(&b.title)),
    }
    // 稳定排序：归档项下沉，且不打乱它们在组内的原有次序。
    items.sort_by_key(|f| is_archived_status(&f.source_status));
}

/// 合并导入片段时的摘要
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FragmentMergeReport {
    pub added: usize,
    pub skipped_duplicate_id: usize,
}

/// 片段管理器
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FragmentManager {
    /// 所有片段
    fragments: Vec<FragmentStats>,
    /// ID 到索引的映射（用于快速查找）
    #[serde(skip)]
    id_map: HashMap<String, usize>,
}

impl Default for FragmentManager {
    fn default() -> Self {
        Self::new()
    }
}

impl FragmentManager {
    /// 创建新的片段管理器
    pub fn new() -> Self {
        Self {
            fragments: Vec::new(),
            id_map: HashMap::new(),
        }
    }

    /// 重建 ID 映射
    fn rebuild_id_map(&mut self) {
        self.id_map.clear();
        for (i, frag) in self.fragments.iter().enumerate() {
            self.id_map.insert(frag.id.clone(), i);
        }
    }

    /// 内置只读运维片段（首次创建个人库或市场缓存为空时使用）。
    pub fn from_starter_fragments() -> Self {
        let mut manager = Self::new();
        if let Err(e) = manager.import_from_json(STARTER_FRAGMENTS_JSON) {
            tracing::warn!("starter fragments parse failed: {e}");
        }
        manager
    }

    /// Initialize from market catalog if available, otherwise seed starter snippets.
    pub fn init_from_market_or_defaults(market: Option<&crate::core::market::MarketFragmentCache>) -> Self {
        let mut manager = Self {
            fragments: Vec::new(),
            id_map: HashMap::new(),
        };
        if let Some(cache) = market {
            if !cache.fragments.is_empty() {
                for item in &cache.fragments {
                    let mut frag = FragmentStats::new(
                        item.id.clone(),
                        item.title.clone(),
                        item.command.clone(),
                        if item.category.is_empty() { "market".to_string() } else { item.category.clone() },
                    );
                    frag.tags = crate::core::team::parse_tags_json(&item.tags);
                    if !frag.tags.iter().any(|t| t.eq_ignore_ascii_case("market")) {
                        frag.tags.push("market".into());
                    }
                    frag.tags.push(format!("mkt:{}", item.id));
                    frag.variables = crate::core::team::parse_variables_json(&item.variables);
                    if is_test_residue_fragment(&frag) {
                        continue;
                    }
                    manager.fragments.push(frag);
                }
                manager.rebuild_id_map();
            }
        }
        if manager.fragments.is_empty() {
            manager = Self::from_starter_fragments();
        }
        manager
    }

    /// 获取默认配置文件路径
    pub fn default_config_path() -> PathBuf {
        let config_dir = dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("mistterm");
        
        // 确保目录存在
        let _ = fs::create_dir_all(&config_dir);
        config_dir.join("fragments.json")
    }

    /// 从文件加载
    pub fn load(path: &PathBuf) -> io::Result<Self> {
        let first_create = !path.exists();
        let mut manager: FragmentManager =
            crate::security::encrypted_file::load_encrypted_json(path);
        if manager.fragments.is_empty() && first_create {
            manager = Self::from_starter_fragments();
            manager.save(path)?;
            return Ok(manager);
        }
        manager.rebuild_id_map();
        // Upgrade migration: strip e2e/GUI smoke leftovers from existing user DBs.
        let purged = manager.purge_test_residue();
        if purged > 0 {
            if manager.fragments.is_empty() {
                manager = Self::from_starter_fragments();
            }
            manager.save(path)?;
            tracing::info!("purged {purged} test-residue snippet(s) from {}", path.display());
        }
        Ok(manager)
    }

    /// Remove e2e/GUI smoke leftovers. Returns how many were deleted.
    pub fn purge_test_residue(&mut self) -> usize {
        let before = self.fragments.len();
        self.fragments
            .retain(|f| !is_test_residue_fragment(f));
        let removed = before.saturating_sub(self.fragments.len());
        if removed > 0 {
            self.rebuild_id_map();
        }
        removed
    }

    /// 保存到文件
    pub fn save(&self, path: &PathBuf) -> io::Result<()> {
        crate::security::encrypted_file::save_encrypted_json(path, self)
    }

    /// 获取所有片段
    pub fn get_all(&self) -> &[FragmentStats] {
        &self.fragments
    }

    /// 旧 UI / 合并分支兼容别名
    pub fn list(&self) -> &[FragmentStats] {
        self.get_all()
    }

    pub fn get(&self, id: &str) -> Option<&FragmentStats> {
        self.get_by_id(id)
    }

    /// 将一次「片段已展开并写入 PTY（含末尾回车）」记为一次使用；`success` 表示 PTY 写入是否成功。
    /// FUNCTIONAL_SPEC §3.3.4 要求的「按远端退出码判定成败」需在 shell 侧配合（如 `PROMPT_COMMAND` 回传）后才能闭环；
    /// 当前实现不把普通交互式命令的退出码与片段自动关联。
    pub fn record_execution(&mut self, id: &str, success: bool, dur_ms: u64) {
        let ms = dur_ms.min(u32::MAX as u64) as u32;
        self.record_usage(id, success, ms);
    }

    /// 按分类获取片段
    pub fn get_by_category(&self, category: &str) -> Vec<&FragmentStats> {
        self.fragments
            .iter()
            .filter(|f| f.category == category)
            .collect()
    }

    /// 获取所有分类
    pub fn get_categories(&self) -> Vec<String> {
        let mut categories: Vec<String> = self.fragments
            .iter()
            .map(|f| f.category.clone())
            .collect();
        categories.sort();
        categories.dedup();
        categories
    }

    /// 按 ID 查找片段
    pub fn get_by_id(&self, id: &str) -> Option<&FragmentStats> {
        self.id_map.get(id).and_then(|&i| self.fragments.get(i))
    }

    /// 按 ID 查找可变引用
    pub fn get_by_id_mut(&mut self, id: &str) -> Option<&mut FragmentStats> {
        self.id_map.get(id).and_then(|&i| self.fragments.get_mut(i))
    }

    /// 按命令查找片段
    pub fn get_by_command(&self, command: &str) -> Option<&FragmentStats> {
        self.fragments.iter().find(|f| f.command == command)
    }

    /// 按命令查找可变引用
    pub fn get_by_command_mut(&mut self, command: &str) -> Option<&mut FragmentStats> {
        self.fragments.iter_mut().find(|f| f.command == command)
    }

    /// 记录使用
    pub fn record_usage(&mut self, id: &str, success: bool, time_ms: u32) {
        if let Some(frag) = self.get_by_id_mut(id) {
            frag.record_usage(success, time_ms);
        }
    }

    /// 记录命令使用（按命令内容查找）
    pub fn record_usage_by_command(&mut self, command: &str, success: bool, time_ms: u32) {
        if let Some(frag) = self.get_by_command_mut(command) {
            frag.record_usage(success, time_ms);
        }
    }

    /// 添加新片段
    pub fn add_fragment(&mut self, title: String, command: String, category: String) -> &FragmentStats {
        self.add_fragment_with_tags(title, command, category, Vec::new())
    }

    /// 添加带标签的片段
    pub fn add_fragment_with_tags(
        &mut self,
        title: String,
        command: String,
        category: String,
        tags: Vec<String>,
    ) -> &FragmentStats {
        let id = Uuid::new_v4().to_string();
        let mut fragment = FragmentStats::new(id, title, command, category);
        fragment.tags = tags;
        self.fragments.push(fragment);
        self.rebuild_id_map();
        self.fragments.last().unwrap()
    }

    /// 添加带标签和变量的片段
    pub fn add_fragment_with_all(
        &mut self,
        title: String,
        command: String,
        category: String,
        tags: Vec<String>,
        variables: Vec<FragmentVariable>,
    ) -> &FragmentStats {
        let id = Uuid::new_v4().to_string();
        let mut fragment = FragmentStats::new(id, title, command, category);
        fragment.tags = tags;
        fragment.variables = variables;
        self.fragments.push(fragment);
        self.rebuild_id_map();
        self.fragments.last().unwrap()
    }

    /// 更新片段元数据（保留统计）
    pub fn update_fragment(
        &mut self,
        id: &str,
        title: String,
        command: String,
        category: String,
        tags: Vec<String>,
    ) -> bool {
        if let Some(frag) = self.get_by_id_mut(id) {
            frag.title = title;
            frag.command = command;
            frag.category = category;
            frag.tags = tags;
            true
        } else {
            false
        }
    }

    /// 更新片段（含变量定义）
    pub fn update_fragment_with_vars(
        &mut self,
        id: &str,
        title: String,
        command: String,
        category: String,
        tags: Vec<String>,
        variables: Vec<FragmentVariable>,
    ) -> bool {
        if let Some(frag) = self.get_by_id_mut(id) {
            frag.title = title;
            frag.command = command;
            frag.category = category;
            frag.tags = tags;
            frag.variables = variables;
            true
        } else {
            false
        }
    }

    /// 删除片段
    pub fn remove_fragment(&mut self, id: &str) -> bool {
        if let Some(&index) = self.id_map.get(id) {
            self.fragments.remove(index);
            self.rebuild_id_map();
            true
        } else {
            false
        }
    }

    /// 排序片段
    pub fn sort(&mut self, sort_by: SortBy) {
        match sort_by {
            SortBy::UsageCount => {
                self.fragments.sort_by(|a, b| {
                    b.usage_count.cmp(&a.usage_count)
                });
            }
            SortBy::SuccessRate => {
                self.fragments.sort_by(|a, b| {
                    b.success_rate().partial_cmp(&a.success_rate())
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
            }
            SortBy::LastUsed => {
                self.fragments.sort_by(|a, b| {
                    b.last_used.cmp(&a.last_used)
                });
            }
            SortBy::Name => {
                self.fragments.sort_by(|a, b| {
                    a.title.cmp(&b.title)
                });
            }
        }
        self.rebuild_id_map();
    }

    pub fn merge_from_other(&mut self, other: &FragmentManager) -> FragmentMergeReport {
        let mut report = FragmentMergeReport::default();
        for f in &other.fragments {
            if is_test_residue_fragment(f) {
                continue;
            }
            if self.id_map.contains_key(&f.id) {
                report.skipped_duplicate_id += 1;
                continue;
            }
            self.fragments.push(f.clone());
            report.added += 1;
        }
        self.rebuild_id_map();
        report
    }

    pub fn replace_with(&mut self, other: FragmentManager) {
        self.fragments = other.fragments;
        self.rebuild_id_map();
    }

    /// 从 `fragments.json` 路径加载并合并或替换到 `target`
    pub fn import_from_json_path(
        path: &PathBuf,
        merge: bool,
        target: &mut Self,
    ) -> io::Result<FragmentMergeReport> {
        let loaded = Self::load(path)?;
        if merge {
            Ok(target.merge_from_other(&loaded))
        } else {
            target.replace_with(loaded);
            Ok(FragmentMergeReport {
                added: target.fragments.len(),
                skipped_duplicate_id: 0,
            })
        }
    }

    /// 导出所有片段为 JSON 字符串
    pub fn export_to_json(&self) -> Result<String, String> {
        serde_json::to_string_pretty(&self.fragments)
            .map_err(|e| format!("JSON导出失败: {}", e))
    }

    /// 从 JSON 字符串导入片段（合并模式，跳过重复 ID 与测试残留）
    pub fn import_from_json(&mut self, json: &str) -> Result<usize, String> {
        let fragments: Vec<FragmentStats> = serde_json::from_str(json)
            .map_err(|e| format!("JSON导入失败: {}", e))?;
        
        let mut added = 0;
        for fragment in fragments {
            if is_test_residue_fragment(&fragment) {
                continue;
            }
            if !self.id_map.contains_key(&fragment.id) {
                let id = fragment.id.clone();
                self.fragments.push(fragment);
                self.id_map.insert(id, self.fragments.len() - 1);
                added += 1;
            }
        }
        
        Ok(added)
    }

    /// 导出片段到文件
    pub fn export_to_file(&self, path: &std::path::Path) -> Result<(), String> {
        let json = self.export_to_json()?;
        std::fs::write(path, json)
            .map_err(|e| format!("写入文件失败: {}", e))
    }

    /// 从文件导入片段
    pub fn import_from_file(&mut self, path: &std::path::Path) -> Result<usize, String> {
        let json = std::fs::read_to_string(path)
            .map_err(|e| format!("读取文件失败: {}", e))?;
        self.import_from_json(&json)
    }

    /// 搜索片段
    pub fn search(&self, query: &str) -> Vec<&FragmentStats> {
        let query_lower = query.to_lowercase();
        self.fragments
            .iter()
            .filter(|f| {
                f.title.to_lowercase().contains(&query_lower)
                    || f.command.to_lowercase().contains(&query_lower)
                    || f.category.to_lowercase().contains(&query_lower)
                    || f.tags.iter().any(|t| t.to_lowercase().contains(&query_lower))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::session::SessionConfig;

    #[test]
    fn starter_fragments_embed_loads() {
        let m = FragmentManager::from_starter_fragments();
        assert!(
            m.fragments.len() >= 8,
            "expected starter library, got {}",
            m.fragments.len()
        );
        assert!(m.fragments.iter().any(|f| f.command.contains("df")));
        let df = m
            .fragments
            .iter()
            .find(|f| f.command.trim() == "df -h")
            .expect("disk usage starter");
        assert_eq!(df.title, "磁盘使用");
        assert_eq!(df.title_en.as_deref(), Some("Disk usage"));
        assert_eq!(df.category, "系统监控");
        assert_eq!(df.category_en.as_deref(), Some("System monitoring"));
        assert!(m.fragments.iter().all(|f| is_starter_fragment(f)));
        assert!(m.fragments.iter().all(|f| !is_test_residue_fragment(f)));
        assert!(m.fragments.iter().any(|f| f.command.trim() == "free -h"));
        assert!(m.fragments.iter().any(|f| f.command.trim() == "uptime"));
        assert!(m
            .fragments
            .iter()
            .any(|f| f.command.contains("top")));
    }

    #[test]
    fn test_residue_filter_matches_gui_sc_and_probe_echo() {
        let mut sc = FragmentStats::new(
            "x".into(),
            "gui-sc-test-57888".into(),
            "echo MIST_FRAG_SC_1791557888".into(),
            "misc".into(),
        );
        assert!(is_test_residue_fragment(&sc));
        sc.title = "My gui helper".into();
        sc.command = "echo hello".into();
        assert!(!is_test_residue_fragment(&sc));
    }

    #[test]
    fn test_residue_filter_matches_e2e_tag_only() {
        let mut f = FragmentStats::new(
            "y".into(),
            "useful ops".into(),
            "df -h".into(),
            "系统监控".into(),
        );
        assert!(!is_test_residue_fragment(&f));
        f.tags = vec!["e2e".into()];
        assert!(is_test_residue_fragment(&f));
        f.tags = vec!["my-e2e-runbook".into()]; // not an exact tag
        assert!(!is_test_residue_fragment(&f));
    }

    #[test]
    fn test_residue_filter_cqls_recommended_only() {
        let mut f = FragmentStats::new(
            "z".into(),
            "cqls".into(),
            "cqls".into(),
            "recommended".into(),
        );
        assert!(is_test_residue_fragment(&f));
        // User-created cqls under a normal category must survive.
        f.category = "数据库".into();
        assert!(!is_test_residue_fragment(&f));
        // Similar title must not be deleted.
        f.category = "recommended".into();
        f.title = "cqls helper".into();
        f.command = "cqls --help".into();
        assert!(!is_test_residue_fragment(&f));
    }

    #[test]
    fn purge_test_residue_keeps_user_snippets() {
        let mut m = FragmentManager::new();
        m.add_fragment(
            "gui-sc-test-58014".into(),
            "echo MIST_FRAG_SC_1791558014".into(),
            "misc".into(),
        );
        m.add_fragment("磁盘使用".into(), "df -h".into(), "系统监控".into());
        m.add_fragment_with_tags(
            "user e2e notes".into(),
            "cat notes.txt".into(),
            "docs".into(),
            vec!["personal".into()],
        );
        let cqls = FragmentStats::new(
            "cqls-id".into(),
            "cqls".into(),
            "cqls".into(),
            "recommended".into(),
        );
        m.fragments.push(cqls);
        m.rebuild_id_map();
        assert_eq!(m.purge_test_residue(), 2);
        assert_eq!(m.get_all().len(), 2);
        assert!(m.get_all().iter().any(|f| f.command == "df -h"));
        assert!(m.get_all().iter().any(|f| f.title == "user e2e notes"));
    }

    #[test]
    fn test_residue_filter_matches_block_test_title() {
        let mut f = FragmentStats::new(
            "drop-id".into(),
            "drop-database-block-test".into(),
            "DROP DATABASE".into(),
            "misc".into(),
        );
        f.tags = vec!["test".into()];
        assert!(is_test_residue_fragment(&f));
        // Title suffix alone is enough (even without the test tag).
        f.tags.clear();
        assert!(is_test_residue_fragment(&f));
        // User lookalike: similar words but not `-block-test` suffix.
        f.title = "drop database block notes".into();
        f.command = "DROP DATABASE mydb; -- after backup".into();
        f.tags = vec!["ops".into()];
        assert!(!is_test_residue_fragment(&f));
        // User title that contains the words but does not end with -block-test.
        f.title = "my-block-test-runbook".into();
        f.command = "cat runbook.md".into();
        assert!(!is_test_residue_fragment(&f));
    }

    #[test]
    fn test_residue_filter_dangerous_sql_with_exact_test_tag() {
        let mut f = FragmentStats::new(
            "sql-id".into(),
            "cleanup stub".into(),
            "DROP DATABASE".into(),
            "misc".into(),
        );
        // No test tag → keep (could be a real ops reminder).
        assert!(!is_test_residue_fragment(&f));
        f.tags = vec!["test".into()];
        assert!(is_test_residue_fragment(&f));
        f.command = "DROP DATABASE;".into();
        assert!(is_test_residue_fragment(&f));
        // Exact tag `test` with a normal command must not match.
        f.command = "df -h".into();
        assert!(!is_test_residue_fragment(&f));
        // Similar tag name is not exact `test`.
        f.command = "DROP DATABASE".into();
        f.tags = vec!["testing".into()];
        assert!(!is_test_residue_fragment(&f));
    }

    #[test]
    fn purge_only_block_test_residue_then_load_backfills_starters() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("fragments.json");
        let mut only_residue = FragmentManager::new();
        let mut drop = FragmentStats::new(
            "drop-id".into(),
            "drop-database-block-test".into(),
            "DROP DATABASE".into(),
            "misc".into(),
        );
        drop.tags = vec!["test".into()];
        only_residue.fragments.push(drop);
        only_residue.rebuild_id_map();
        only_residue.save(&path).expect("save residue-only library");

        let loaded = FragmentManager::load(&path).expect("load migrates");
        assert!(
            loaded
                .get_all()
                .iter()
                .all(|f| !is_test_residue_fragment(f)),
            "residue must be gone"
        );
        assert!(
            !loaded
                .get_all()
                .iter()
                .any(|f| f.title == "drop-database-block-test"),
            "drop-database-block-test must not remain"
        );
        assert!(
            loaded.get_all().len() >= 8,
            "empty-after-purge must backfill starters, got {}",
            loaded.get_all().len()
        );
        assert!(loaded.get_all().iter().any(|f| f.command.trim() == "free -h"));
        assert!(loaded.get_all().iter().any(|f| f.command.trim() == "df -h"));
        assert!(loaded.get_all().iter().any(|f| f.command.trim() == "uptime"));
    }

    #[test]
    fn purge_residue_keeps_user_when_mixed_then_no_starter_clobber() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("fragments.json");
        let mut m = FragmentManager::new();
        let mut drop = FragmentStats::new(
            "drop-id".into(),
            "drop-database-block-test".into(),
            "DROP DATABASE".into(),
            "misc".into(),
        );
        drop.tags = vec!["test".into()];
        m.fragments.push(drop);
        m.add_fragment("我的脚本".into(), "echo hello".into(), "个人".into());
        m.rebuild_id_map();
        m.save(&path).expect("save mixed");

        let loaded = FragmentManager::load(&path).expect("load");
        assert_eq!(loaded.get_all().len(), 1);
        assert_eq!(loaded.get_all()[0].title, "我的脚本");
        assert!(!loaded.get_all().iter().any(|f| is_starter_fragment(f)));
    }

    #[test]
    fn test_substitute_angle_placeholders() {
        let pairs = vec![
            ("svc".into(), "nginx".into()),
            ("path".into(), "/tmp".into()),
        ];
        let out = substitute_angle_placeholders("systemctl status <svc> <path>", &pairs);
        assert_eq!(out, "systemctl status nginx /tmp");
    }

    #[test]
    fn test_expand_fragment_command_md5_inside_rhai_then_plain_user() {
        let mut m = std::collections::HashMap::new();
        m.insert("user".into(), "alice".into());
        let out =
            expand_fragment_command_stages("echo u_{{ md5(<user>) }}_<user>", None, &m)
                .expect("inside-{{ }} `<user>` is quoted before Rhai");
        assert!(!out.contains('<'), "{}", out);
        assert!(!out.contains("{{"), "{}", out);
        assert!(
            out.contains("alice"),
            "trailing `_<user>` should become `_alice`: {}",
            out
        );
    }

    #[test]
    fn test_expand_fragment_command_stages_order() {
        let s = SessionConfig {
            id: "1".into(),
            name: "生产".into(),
            group: "g".into(),
            host: "10.1.2.3".into(),
            port: 22,
            username: "alice".into(),
            password: String::new(),
            private_key_path: String::new(),
            last_connected_at: None,
            ..SessionConfig::default()
        };
        let mut extras = HashMap::new();
        extras.insert("svc".into(), "127.0.0.1".into());
        let out = expand_fragment_command_stages(
            "ping <svc> @ <host> — {{ 1 + 2 }}",
            Some(&s),
            &extras,
        )
        .unwrap();
        assert!(out.contains("127.0.0.1"));
        assert!(out.contains("10.1.2.3"));
        assert!(
            out.contains("3"),
            "Rhai scalar should stringify in output: {}",
            out
        );
        assert!(!out.contains("{{"));
    }

    #[test]
    fn test_expand_command_template() {
        let s = SessionConfig {
            id: "1".into(),
            name: "生产".into(),
            group: "g".into(),
            host: "10.0.0.1".into(),
            port: 2222,
            username: "ubuntu".into(),
            password: String::new(),
            private_key_path: String::new(),
            last_connected_at: None,
            ..SessionConfig::default()
        };
        let mut m = HashMap::new();
        m.insert("service".into(), "nginx".into());
        let t = "ssh <user>@<host> -p <port> restart <service>";
        let out = expand_command_template(t, Some(&s), &m);
        assert_eq!(out, "ssh ubuntu@10.0.0.1 -p 2222 restart nginx");
        assert_eq!(
            expand_command_template("echo hello-<session>", Some(&s), &HashMap::new()),
            "echo hello-生产"
        );
        assert_eq!(
            expand_command_template("echo hello-<session_name>", Some(&s), &HashMap::new()),
            "echo hello-生产"
        );
        // `<name>` 是用户填写变量，不是会话名别名（#510 验收：要弹 Fill variables）。
        assert_eq!(
            expand_command_template("echo hello-<name>", Some(&s), &HashMap::new()),
            "echo hello-<name>"
        );
        let mut named = HashMap::new();
        named.insert("name".into(), "world".into());
        assert_eq!(
            expand_command_template("echo hello-<name>", Some(&s), &named),
            "echo hello-world"
        );
    }

    #[test]
    fn test_list_placeholder_keys() {
        let t = "echo <a> and <b> <a>";
        assert_eq!(list_placeholder_keys(t), vec!["a", "b"]);
    }

    #[test]
    fn test_list_placeholder_keys_skips_rhai_blocks() {
        let t = "{{ a + b }} <host>";
        assert_eq!(list_placeholder_keys(t), vec!["host"]);
    }

    #[test]
    fn test_fragment_stats_human_readable() {
        let mut stats = FragmentStats::new(
            "test-id".to_string(),
            "Test Command".to_string(),
            "echo test".to_string(),
            "Test".to_string(),
        );
        
        // 无使用记录
        assert_eq!(stats.human_readable(), "0次 · 0%成功 · 0ms");
        
        // 记录使用
        stats.record_usage(true, 500);
        stats.record_usage(true, 1500);
        stats.record_usage(false, 300);
        
        let readable = stats.human_readable();
        assert!(readable.contains("3次"));
        assert!(readable.contains("67%")); // 2/3 成功
        assert!(readable.contains("766ms")); // 平均耗时
    }

    #[test]
    fn test_fragment_manager() {
        let mut manager = FragmentManager::new();

        manager.fragments.push(FragmentStats::new(
            "test-1".to_string(),
            "Docker PS".to_string(),
            "docker ps".to_string(),
            "docker".to_string(),
        ));
        manager.fragments.push(FragmentStats::new(
            "test-2".to_string(),
            "Docker Images".to_string(),
            "docker images".to_string(),
            "docker".to_string(),
        ));
        manager.rebuild_id_map();

        assert!(!manager.get_all().is_empty());

        let categories = manager.get_categories();
        assert!(!categories.is_empty());

        let first_id = manager.get_all().first().unwrap().id.clone();
        manager.record_usage(&first_id, true, 1000);

        let first_updated = manager.get_by_id(&first_id).unwrap();
        assert_eq!(first_updated.usage_count, 1);
        assert_eq!(first_updated.success_count, 1);
    }

    #[test]
    fn test_fragment_manager_sort() {
        let mut manager = FragmentManager::new();
        
        // 记录不同使用次数 - 先克隆需要的 ID，避免借用冲突
        let fragment_ids: Vec<String> = manager.get_all().iter().take(3).map(|f| f.id.clone()).collect();
        if fragment_ids.len() >= 3 {
            manager.record_usage(&fragment_ids[0], true, 100);
            manager.record_usage(&fragment_ids[0], true, 100);
            manager.record_usage(&fragment_ids[1], true, 100);
        }
        
        manager.sort(SortBy::UsageCount);
        
        let sorted = manager.get_all();
        for i in 0..sorted.len().saturating_sub(1) {
            assert!(sorted[i].usage_count >= sorted[i + 1].usage_count);
        }
    }

    #[test]
    fn test_fragment_manager_search() {
        let mut manager = FragmentManager::new();

        manager.fragments.push(FragmentStats::new(
            "docker-1".to_string(),
            "Docker PS".to_string(),
            "docker ps".to_string(),
            "containers".to_string(),
        ));
        manager.fragments.push(FragmentStats::new(
            "docker-2".to_string(),
            "Docker Images".to_string(),
            "docker images".to_string(),
            "images".to_string(),
        ));
        manager.rebuild_id_map();

        let results = manager.search("docker");
        assert!(!results.is_empty());

        for frag in results {
            let found = frag.title.to_lowercase().contains("docker")
                || frag.command.to_lowercase().contains("docker")
                || frag.category.to_lowercase().contains("docker");
            assert!(found);
        }
    }

    #[test]
    fn archived_status_matches_only_explicit_archived() {
        assert!(is_archived_status("archived"));
        assert!(is_archived_status("Archived"));
        assert!(!is_archived_status("published"));
        assert!(!is_archived_status("draft"));
        assert!(!is_archived_status(""));
    }

    #[test]
    fn archived_fragments_sink_to_bottom_for_every_sort() {
        let make = |id: &str, title: &str, usage: u32, status: &str| {
            let mut f = FragmentStats::new(
                id.to_string(),
                title.to_string(),
                "cmd".to_string(),
                "cat".to_string(),
            );
            f.usage_count = usage;
            f.source_status = status.to_string();
            f
        };
        // 故意把 archived 放在最前面，验证会被压到底部
        let base = vec![
            make("a", "Zeta", 1, "archived"),
            make("b", "Alpha", 9, "published"),
            make("c", "Beta", 5, "draft"),
            make("d", "Yankee", 7, "archived"),
        ];

        for sort in [
            SortBy::UsageCount,
            SortBy::SuccessRate,
            SortBy::LastUsed,
            SortBy::Name,
        ] {
            let mut items = base.clone();
            sort_fragments_with_archived_last(&mut items, sort);
            let first_archived = items
                .iter()
                .position(|f| is_archived_status(&f.source_status))
                .expect("archived items present");
            assert!(
                items[first_archived..]
                    .iter()
                    .all(|f| is_archived_status(&f.source_status)),
                "archived items must be contiguous at the tail for {sort:?}"
            );
            assert_eq!(items.len(), 4);
        }

        // Name 排序下确认层级内部仍按名称升序：Alpha < Beta | Yanke < Zeta
        let mut by_name = base.clone();
        sort_fragments_with_archived_last(&mut by_name, SortBy::Name);
        let titles: Vec<&str> = by_name.iter().map(|f| f.title.as_str()).collect();
        assert_eq!(titles, vec!["Alpha", "Beta", "Yankee", "Zeta"]);

        // UsageCount 降序且归档置底
        let mut by_usage = base.clone();
        sort_fragments_with_archived_last(&mut by_usage, SortBy::UsageCount);
        let ids: Vec<&str> = by_usage.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, vec!["b", "c", "d", "a"]);
    }
}