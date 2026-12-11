//! 仓库维护任务：按 `plugins/plugins.toml` 管理外部插件桥接 crate。
//!
//! 外部插件仓库不能作为本仓库的 workspace 成员（会报 wrong workspace），因此
//! 这里生成一层极薄的桥接 crate，用**路径依赖**指向插件仓库里的插件 crate；
//! 这样 `cargo build` 就会把插件编进来，插件自己的 workspace 配置也不受影响。
//!
//! 用法：
//! 配置在 `plugins/plugins.toml`（TOML）。
//!
//! - `cargo xtask plugins sync`   同步（必要时克隆）并生成桥接 crate（不联网更新已有仓库）
//! - `cargo xtask plugins update` 联网更新已存在的插件仓库（rev 锁定 / branch 跟随 / 缺省默认分支）
//! - `cargo xtask plugins --check` 校验生成结果是否与配置一致（CI 用）
//! - `cargo xtask plugins test`   逐个 `cargo test` 已启用的插件

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// `plugins.conf` 中的一条插件配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginEntry {
    /// 插件名（`[plugin.<name>]` 的表名）。
    pub name: String,
    /// 插件仓库相对/绝对路径。
    pub path: String,
    /// 插件 crate 在插件仓库内的相对路径。
    ///
    /// 桥接 crate 只把该目录当作路径依赖，因此不会读取插件仓库根的
    /// workspace，也不会把插件强行并入本仓库的 workspace。
    pub crate_dir: Option<String>,
    /// 仓库地址（缺失时不同步克隆）。
    pub url: Option<String>,
    /// 固定版本（commit / tag）；配置后忽略 `branch`。
    pub rev: Option<String>,
    /// 跟随的分支（仅当未配置 `rev` 时生效；缺省则用远端默认分支）。
    pub branch: Option<String>,
    /// 插件 crate 里实现了 `Plugin` 的类型名（如 `ClipboardPlugin`）。
    ///
    /// 桥接 crate 按这些类型名实例化并交给聚合 crate 注册；空列表表示
    /// 该插件不导出任何可注册插件。
    pub plugins: Vec<String>,
    /// 是否启用；只有启用的插件才生成桥接 crate。
    pub enabled: bool,
    /// 是否导出原生 GPUI Surface 工厂（插件 crate 需提供 `native_factories`）。
    pub native: bool,
}

/// 解析 `plugins.toml`。
pub fn parse_conf(text: &str) -> Result<Vec<PluginEntry>, String> {
    let value: toml::Value = toml::from_str(text).map_err(|error| format!("failed to parse plugins.toml: {error}"))?;
    let plugins = value
        .get("plugin")
        .and_then(toml::Value::as_table)
        .ok_or_else(|| "plugins.toml has no [plugin.*] sections".to_string())?;
    let mut entries = Vec::new();
    for (name, table) in plugins {
        let table = table
            .as_table()
            .ok_or_else(|| format!("[plugin.{name}] is not a table"))?;
        let path = table
            .get("path")
            .and_then(toml::Value::as_str)
            .ok_or_else(|| format!("[plugin.{name}] is missing `path`"))?
            .to_string();
        entries.push(PluginEntry {
            name: name.clone(),
            path,
            crate_dir: table
                .get("crate_dir")
                .and_then(toml::Value::as_str)
                .map(str::to_string),
            url: table.get("url").and_then(toml::Value::as_str).map(str::to_string),
            rev: table.get("rev").and_then(toml::Value::as_str).map(str::to_string),
            branch: table
                .get("branch")
                .and_then(toml::Value::as_str)
                .map(str::to_string),
            plugins: table
                .get("plugins")
                .and_then(toml::Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(toml::Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            enabled: table
                .get("enabled")
                .and_then(toml::Value::as_bool)
                .unwrap_or(true),
            native: table
                .get("native")
                .and_then(toml::Value::as_bool)
                .unwrap_or(false),
        });
    }
    Ok(entries)
}

/// 桥接 crate 的目录名。
pub fn bridge_dir_name(plugin_name: &str) -> String {
    format!("flick-plugin-bridge-{}", plugin_name.replace(['/', '\\', ' '], "-"))
}

/// 桥接 crate 的包名（与目录名一致）。
pub fn bridge_package_name(plugin_name: &str) -> String {
    bridge_dir_name(plugin_name)
}

/// 生成桥接 crate 的 `Cargo.toml` 内容。
pub fn bridge_manifest(
    plugin_name: &str,
    dependency_name: &str,
    dependency_dir: &Path,
    flick_plugin_dir: &Path,
    flick_surface_gpui_dir: &Path,
    native: bool,
) -> String {
    let native_dep = if native {
        let flick_domain_dir = flick_plugin_dir
            .parent()
            .unwrap_or(flick_plugin_dir)
            .join("flick-domain");
        // 原生工厂的 trait 现在住在 `flick-surface-gpui`：插件界面层不再依赖
        // gpui 宿主（`flick-ui`），桥接 crate 也就不该再引它。
        format!(
            "flick-domain = {{ path = {:?} }}\nflick-surface-gpui = {{ path = {:?} }}\n",
            flick_domain_dir.display().to_string(),
            flick_surface_gpui_dir.display().to_string()
        )
    } else {
        String::new()
    };
    format!(
        "# 由 `cargo xtask plugins sync` 生成，请勿手工编辑。\n\
         [package]\n\
         name = \"{}\"\n\
         version = \"0.1.0\"\n\
         edition = \"2021\"\n\
         publish = false\n\n\
         [dependencies]\n\
         {} = {{ path = {:?} }}\n\
         flick-plugin = {{ path = {:?} }}\n\
         {}",
        bridge_package_name(plugin_name),
        dependency_name,
        dependency_dir.display().to_string(),
        flick_plugin_dir.display().to_string(),
        native_dep
    )
}

/// 生成桥接 crate 的 `lib.rs` 内容。
pub fn bridge_lib(plugin_name: &str, dependency_name: &str, types: &[String], native: bool) -> String {
    let ident = dependency_name.replace('-', "_");
    let native_fn = if native {
        format!(
            "\n/// 插件声明的原生 Surface 工厂与元数据（由插件 crate 的 `native_factories` 提供）。\npub fn native_factories() -> Vec<(String, String, flick_domain::NativeSurfaceMeta, std::sync::Arc<dyn flick_surface_gpui::NativeSurfaceFactory>)> {{\n    {ident}::native_factories()\n}}\n"
        )
    } else {
        String::new()
    };
    let mut body = String::new();
    for ty in types {
        body.push_str(&format!("        std::sync::Arc::new({ident}::{ty}),\n"));
    }
    format!(
        "//! 由 `cargo xtask plugins sync` 生成，请勿手工编辑。\n\
         //! 桥接插件 `{plugin_name}`：把插件 crate 导出的 `Plugin` 实例交给宿主。\n\n\
         pub fn plugins() -> Vec<std::sync::Arc<dyn flick_plugin::Plugin>> {{\n    vec![\n{body}    ]\n}}\n{native_fn}"
    )
}

/// 在插件目录里找插件 crate（优先根目录，其次一层子目录）。
fn find_plugin_manifest(plugin_dir: &Path) -> Option<(PathBuf, String)> {
    let root = plugin_dir.join("Cargo.toml");
    if let Some(name) = package_name(&root) {
        return Some((plugin_dir.to_path_buf(), name));
    }
    let entries = fs::read_dir(plugin_dir).ok()?;
    let mut found = None;
    for entry in entries.flatten() {
        let candidate = entry.path().join("Cargo.toml");
        if let Some(name) = package_name(&candidate) {
            found = Some((entry.path(), name));
            break;
        }
    }
    found
}

/// 读取 `Cargo.toml` 的 `[package] name`。
fn package_name(manifest: &Path) -> Option<String> {
    let text = fs::read_to_string(manifest).ok()?;
    let value: toml::Value = toml::from_str(&text).ok()?;
    value
        .get("package")?
        .get("name")?
        .as_str()
        .map(str::to_string)
}

/// 生成一条插件的桥接 crate（返回包名）。
fn sync_entry(entry: &PluginEntry, workspace: &Path, update: bool) -> Result<Option<(String, bool)>, String> {
    if !entry.enabled {
        return Ok(None);
    }
    let plugin_dir = workspace.join(&entry.path);
    if !plugin_dir.is_dir() {
        // 目录缺失：克隆并按 rev/branch 落位。
        sync_repository(entry, &plugin_dir)?;
    } else if update {
        // 已存在且要求更新：必须是 git 仓库，否则视为半初始化状态直接报错。
        if !plugin_dir.join(".git").exists() {
            return Err(format!(
                "{} exists but is not a git repository; cannot update",
                plugin_dir.display()
            ));
        }
        update_repository(entry, &plugin_dir)?;
    }
    // 优先使用配置里显式声明的 crate 目录；未声明时才自动探测。
    let declared = entry
        .crate_dir
        .as_ref()
        .map(|dir| plugin_dir.join(dir))
        .filter(|dir| dir.join("Cargo.toml").is_file());
    let found = declared
        .and_then(|dir| package_name(&dir.join("Cargo.toml")).map(|name| (dir, name)))
        .or_else(|| find_plugin_manifest(&plugin_dir));
    let Some((crate_dir, dependency_name)) = found else {
        eprintln!(
            "skip {}: no plugin crate Cargo.toml under {} (set crate_dir in plugins.toml)",
            entry.name,
            plugin_dir.display()
        );
        return Ok(None);
    };
    let bridge_dir = workspace.join("plugin-bridges").join(bridge_dir_name(&entry.name));
    fs::create_dir_all(&bridge_dir).map_err(|error| format!("failed to create {}: {error}", bridge_dir.display()))?;
    if entry.plugins.is_empty() {
        eprintln!(
            "warning: {} declares no plugins = [\"Type\"]; the bridge crate will register nothing",
            entry.name
        );
    }
    fs::write(
        bridge_dir.join("Cargo.toml"),
        bridge_manifest(
            &entry.name,
            &dependency_name,
            &crate_dir,
            &workspace.join("crates").join("flick-plugin"),
            &workspace.join("crates").join("flick-surface-gpui"),
            entry.native,
        ),
    )
    .map_err(|error| format!("failed to write bridge Cargo.toml: {error}"))?;
    fs::create_dir_all(bridge_dir.join("src")).map_err(|error| error.to_string())?;
    fs::write(
        bridge_dir.join("src").join("lib.rs"),
        bridge_lib(&entry.name, &dependency_name, &entry.plugins, entry.native),
    )
        .map_err(|error| format!("failed to write bridge lib.rs: {error}"))?;
    Ok(Some((bridge_package_name(&entry.name), entry.native)))
}

/// 插件仓库的目标版本来源。
#[derive(Debug, PartialEq, Eq)]
enum PullTarget {
    /// 固定的 commit / tag。
    Rev(String),
    /// 跟随的远端分支。
    Branch(String),
    /// 远端默认分支。
    Default,
}

/// 根据配置决定目标版本来源：`rev` > `branch` > 默认分支。
fn pull_target(entry: &PluginEntry) -> PullTarget {
    if let Some(rev) = &entry.rev {
        PullTarget::Rev(rev.clone())
    } else if let Some(branch) = &entry.branch {
        PullTarget::Branch(branch.clone())
    } else {
        PullTarget::Default
    }
}

/// 从 `git ls-remote --symref origin HEAD` 的输出里解析默认分支名。
///
/// 期望首行形如 `ref: refs/heads/main\tHEAD`。
fn parse_symref_branch(output: &str) -> Option<String> {
    for line in output.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("ref: ") {
            let reference = rest.split('\t').next().unwrap_or(rest).trim();
            if let Some(branch) = reference.strip_prefix("refs/heads/") {
                return Some(branch.to_string());
            }
        }
    }
    None
}

/// 探测远端默认分支：优先 `ls-remote --symref`，失败退回本地 `origin/HEAD`。
fn remote_default_branch(dir: &Path) -> Result<String, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["ls-remote", "--symref", "origin", "HEAD"])
        .output()
        .map_err(|error| format!("git ls-remote failed: {error}"))?;
    let symref = if output.status.success() {
        parse_symref_branch(&String::from_utf8_lossy(&output.stdout))
    } else {
        None
    };
    if let Some(branch) = symref {
        return Ok(branch);
    }
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["symbolic-ref", "--short", "refs/remotes/origin/HEAD"])
        .output()
        .map_err(|error| format!("git symbolic-ref failed: {error}"))?;
    if output.status.success() {
        let reference = String::from_utf8_lossy(&output.stdout);
        if let Some(branch) = reference.trim().strip_prefix("origin/") {
            return Ok(branch.to_string());
        }
    }
    Err("cannot determine remote default branch".to_string())
}

/// 在 `dir` 内执行一条 git 命令，非零退出即报错。
fn run_git(dir: &Path, args: &[&str]) -> Result<(), String> {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .status()
        .map_err(|error| format!("git {} failed: {error}", args.join(" ")))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("git {} failed", args.join(" ")))
    }
}

/// 读取当前 HEAD 的短 hash（失败返回 `None`，仅用于打印）。
fn head_short(dir: &Path) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// 克隆完成后按目标来源落位（分支 / rev）。默认分支无需额外操作。
fn checkout_target(entry: &PluginEntry, dir: &Path) -> Result<(), String> {
    match pull_target(entry) {
        PullTarget::Rev(rev) => run_git(dir, &["checkout", rev.as_str()]),
        PullTarget::Branch(branch) => run_git(dir, &["checkout", branch.as_str()]),
        PullTarget::Default => Ok(()),
    }
}

/// 缺失插件仓库时按 `url` 克隆，并按 rev/branch 落位。
fn sync_repository(entry: &PluginEntry, target: &Path) -> Result<(), String> {
    let Some(url) = &entry.url else {
        return Err(format!("{} does not exist and no url is configured", target.display()));
    };
    let status = Command::new("git")
        .args(["clone", url])
        .arg(target)
        .status()
        .map_err(|error| format!("git clone failed: {error}"))?;
    if !status.success() {
        return Err(format!("git clone {url} failed"));
    }
    checkout_target(entry, target)
}

/// 把已存在的插件仓库更新到目标来源（`plugins update` 使用，会联网）。
fn update_repository(entry: &PluginEntry, dir: &Path) -> Result<(), String> {
    let before = head_short(dir).unwrap_or_else(|| "?".to_string());
    run_git(dir, &["fetch", "--prune", "--tags", "origin"])?;
    match pull_target(entry) {
        PullTarget::Rev(rev) => run_git(dir, &["checkout", rev.as_str()])?,
        PullTarget::Branch(branch) => {
            let tracking = format!("origin/{branch}");
            run_git(dir, &["checkout", "-B", branch.as_str(), tracking.as_str()])?;
        }
        PullTarget::Default => {
            let branch = remote_default_branch(dir)?;
            let tracking = format!("origin/{branch}");
            run_git(dir, &["checkout", "-B", branch.as_str(), tracking.as_str()])?;
        }
    }
    let after = head_short(dir).unwrap_or_else(|| "?".to_string());
    println!("updated {}: {before} -> {after}", entry.name);
    Ok(())
}

/// 确认注册 crate 已由 `scripts/bootstrap-plugins.sh` 初始化。
///
/// 真实 `Cargo.toml` / `src/lib.rs` 不入库，缺失时 workspace 根本加载不了，
/// 因此这里给出可操作的提示后直接退出。
fn ensure_bootstrapped(workspace: &Path) {
    let dir = workspace.join("plugin-bridges").join("flick-plugin-register");
    for relative in ["Cargo.toml", "src/lib.rs"] {
        if !dir.join(relative).is_file() {
            eprintln!(
                "plugin register crate is not initialized (missing {}); run scripts/bootstrap-plugins.sh first",
                dir.join(relative).display()
            );
            std::process::exit(1);
        }
    }
}

/// 校验聚合 crate 已包含全部桥接依赖（提示先跑 `cargo xtask plugins sync`）。
fn verify_aggregator(workspace: &Path, packages: &[(String, bool)]) -> Result<(), String> {
    let lib = fs::read_to_string(
        workspace
            .join("plugin-bridges")
            .join("flick-plugin-register")
            .join("src")
            .join("lib.rs"),
    )
    .map_err(|error| error.to_string())?;
    for (package, _) in packages {
        let ident = package.replace('-', "_");
        if !lib.contains(&format!("{ident}::plugins()")) {
            return Err(format!(
                "aggregator crate is out of date: missing {package}; run `cargo xtask plugins sync`"
            ));
        }
    }
    Ok(())
}

/// 替换文本中 `begin`/`end` 标记之间的内容（保留标记行本身）。
fn replace_marked(text: &str, begin: &str, end: &str, body: &str) -> Result<String, String> {
    let body = if body.is_empty() {
        "\n".to_string()
    } else if body.starts_with('\n') {
        body.to_string()
    } else {
        format!("\n{body}")
    };
    let start = text.find(begin).ok_or_else(|| format!("missing marker {begin}"))? + begin.len();
    let stop = text[start..]
        .find(end)
        .map(|offset| start + offset)
        .ok_or_else(|| format!("missing marker {end}"))?;
    Ok(format!("{}{}{}", &text[..start], body, &text[stop..]))
}

/// 重写聚合 crate 的依赖段与注册生成区（幂等）。
fn rewrite_aggregator(workspace: &Path, packages: &[(String, bool)]) -> Result<(), String> {
    let dir = workspace.join("plugin-bridges").join("flick-plugin-register");
    let manifest_path = dir.join("Cargo.toml");
    let manifest = fs::read_to_string(&manifest_path).map_err(|error| error.to_string())?;
    let mut deps = String::new();
    for (package, _) in packages {
        deps.push_str(&format!(
            "{package} = {{ path = \"../{package}\" }}\n"
        ));
    }
    let manifest = replace_marked(&manifest, "# BEGIN GENERATED DEPS", "# END GENERATED DEPS", &deps)?;
    fs::write(&manifest_path, manifest).map_err(|error| error.to_string())?;

    let lib_path = dir.join("src").join("lib.rs");
    let lib = fs::read_to_string(&lib_path).map_err(|error| error.to_string())?;
    let mut body = String::new();
    let mut native_body = String::new();
    for (package, native) in packages {
        let ident = package.replace('-', "_");
        body.push_str(&format!(
            "    for plugin in {ident}::plugins() {{\n        let plugin_id = plugin.manifest().id;\n        match runtime.register_external_plugin(plugin.as_ref()).await {{\n            Ok(()) => registered += 1,\n            Err(error) => tracing::warn!(%plugin_id, ?error, \"failed to register external plugin\"),\n        }}\n    }}\n"
        ));
        if *native {
            native_body.push_str(&format!(
                "    for (plugin_id, surface_id, meta, factory) in {ident}::native_factories() {{\n        metadata.push((plugin_id.clone(), surface_id.clone(), meta.clone()));\n        registry.register(&plugin_id, &surface_id, meta, factory);\n    }}\n"
            ));
        }
    }
    let lib = replace_marked(&lib, "// BEGIN GENERATED", "// END GENERATED", &body)?;
    let lib = replace_marked(
        &lib,
        "// BEGIN GENERATED NATIVE",
        "// END GENERATED NATIVE",
        &native_body,
    )?;
    fs::write(&lib_path, lib).map_err(|error| error.to_string())
}

/// 判断桥接 crate 是否已存在（用于 `--check`）。
fn bridge_exists(workspace: &Path, entry: &PluginEntry) -> bool {
    workspace
        .join("plugin-bridges")
        .join(bridge_dir_name(&entry.name))
        .join("Cargo.toml")
        .is_file()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let workspace = std::env::current_dir().expect("current directory is unavailable");
    let sub = args.get(1).map(String::as_str).unwrap_or("sync");
    ensure_bootstrapped(&workspace);
    // 优先 `plugins.toml`，兼容旧名 `plugins.conf`（两者内容都是 TOML）。
    let mut conf_path = workspace.join("plugins").join("plugins.toml");
    if !conf_path.is_file() {
        conf_path = workspace.join("plugins").join("plugins.conf");
    }
    let text = fs::read_to_string(&conf_path).unwrap_or_else(|error| {
        eprintln!("failed to read {}: {error}", conf_path.display());
        std::process::exit(1);
    });
    let entries = parse_conf(&text).unwrap_or_else(|error| {
        eprintln!("{error}");
        std::process::exit(1);
    });
    let mut failed = false;
    let mut packages = Vec::new();
    for entry in &entries {
        match sub {
            "--check" => {
                let expected = entry.enabled && bridge_exists(&workspace, entry);
                if entry.enabled && !expected {
                    eprintln!("missing bridge crate: {}", bridge_dir_name(&entry.name));
                    failed = true;
                } else if expected {
                    packages.push((bridge_package_name(&entry.name), entry.native));
                }
            }
            "test" => {
                if entry.enabled && bridge_exists(&workspace, entry) {
                    packages.push((bridge_package_name(&entry.name), entry.native));
                }
            }
            "update" => match sync_entry(entry, &workspace, true) {
                Ok(Some((package, native))) => {
                    println!("generated {package}");
                    packages.push((package, native));
                }
                Ok(None) => {}
                Err(error) => {
                    eprintln!("{error}");
                    failed = true;
                }
            },
            _ => match sync_entry(entry, &workspace, false) {
                Ok(Some((package, native))) => {
                    println!("generated {package}");
                    packages.push((package, native));
                }
                Ok(None) => {}
                Err(error) => {
                    eprintln!("{error}");
                    failed = true;
                }
            },
        }
    }
    if (sub == "sync" || sub == "update") && !failed {
        if let Err(error) = rewrite_aggregator(&workspace, &packages) {
            eprintln!("failed to update aggregator crate: {error}");
            failed = true;
        }
    }
    if sub == "--check" && !failed {
        if let Err(error) = verify_aggregator(&workspace, &packages) {
            eprintln!("{error}");
            failed = true;
        }
    }
    if sub == "test" {
        for (package, _) in packages {
            let status = Command::new("cargo")
                .args(["test", "-p", &package])
                .status()
                .expect("cargo test failed");
            failed |= !status.success();
        }
    }
    if failed {
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONF: &str = r#"
[plugin.flick-plugin-clipboard]
    path = "plugins/flick-plugin-clipboard"
    crate_dir = "crates/flick-plugin-clipboard"
    url = "https://github.com/greenhand520/flick-plugin-clipboard.git"
    rev = "9f3c1ab"
    plugins = ["ClipboardPlugin"]
    enabled = true
"#;

    #[test]
    fn parses_table_style_conf() {
        let entries = parse_conf(CONF).expect("should parse");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "flick-plugin-clipboard");
        assert_eq!(entries[0].path, "plugins/flick-plugin-clipboard");
        assert_eq!(
            entries[0].crate_dir.as_deref(),
            Some("crates/flick-plugin-clipboard")
        );
        assert_eq!(entries[0].rev.as_deref(), Some("9f3c1ab"));
        assert_eq!(entries[0].plugins, vec!["ClipboardPlugin".to_string()]);
        assert!(entries[0].enabled);
    }

    #[test]
    fn parses_branch_field() {
        let conf = r#"
[plugin.demo]
    path = "plugins/demo"
    url = "https://example.com/demo.git"
    branch = "develop"
    plugins = ["DemoPlugin"]
    enabled = true
"#;
        let entries = parse_conf(conf).expect("should parse");
        assert_eq!(entries[0].branch.as_deref(), Some("develop"));
        assert_eq!(entries[0].rev, None);
    }

    #[test]
    fn pull_target_prefers_rev_then_branch_then_default() {
        let base = PluginEntry {
            name: "demo".into(),
            path: "plugins/demo".into(),
            crate_dir: None,
            url: None,
            rev: None,
            branch: None,
            plugins: vec![],
            enabled: true,
            native: false,
        };
        assert_eq!(pull_target(&base), PullTarget::Default);
        let with_branch = PluginEntry {
            branch: Some("dev".into()),
            ..base.clone()
        };
        assert_eq!(pull_target(&with_branch), PullTarget::Branch("dev".into()));
        let with_rev = PluginEntry {
            rev: Some("abc".into()),
            branch: Some("dev".into()),
            ..base.clone()
        };
        assert_eq!(pull_target(&with_rev), PullTarget::Rev("abc".into()));
    }

    #[test]
    fn parses_default_branch_from_symref_output() {
        let output = "ref: refs/heads/main\tHEAD\n1234567890abcdef\tHEAD\n";
        assert_eq!(parse_symref_branch(output).as_deref(), Some("main"));
        assert_eq!(parse_symref_branch("no symref here\n"), None);
    }

    #[test]
    fn bridge_manifest_points_at_plugin_crate() {
        let manifest = bridge_manifest(
            "demo",
            "demo-plugin",
            Path::new("/tmp/plugins/demo"),
            Path::new("/tmp/flick/crates/flick-plugin"),
            Path::new("/tmp/flick/crates/flick-surface-gpui"),
            false,
        );
        assert!(manifest.contains("name = \"flick-plugin-bridge-demo\""));
        assert!(manifest.contains("demo-plugin = { path = \"/tmp/plugins/demo\" }"));
    }

    #[test]
    fn bridge_manifest_adds_surface_gpui_when_native() {
        let manifest = bridge_manifest(
            "demo",
            "demo-plugin",
            Path::new("/tmp/plugins/demo"),
            Path::new("/tmp/flick/crates/flick-plugin"),
            Path::new("/tmp/flick/crates/flick-surface-gpui"),
            true,
        );
        assert!(manifest.contains(
            "flick-surface-gpui = { path = \"/tmp/flick/crates/flick-surface-gpui\" }"
        ));
        let without = bridge_manifest(
            "demo",
            "demo-plugin",
            Path::new("/tmp/plugins/demo"),
            Path::new("/tmp/flick/crates/flick-plugin"),
            Path::new("/tmp/flick/crates/flick-surface-gpui"),
            false,
        );
        assert!(!without.contains("flick-surface-gpui"));
    }

    #[test]
    fn bridge_lib_exports_native_factories_when_native() {
        let lib = bridge_lib("demo", "demo-plugin", &["DemoPlugin".to_string()], true);
        assert!(lib.contains("pub fn native_factories()"));
        assert!(lib.contains("demo_plugin::native_factories()"));
        let without = bridge_lib("demo", "demo-plugin", &["DemoPlugin".to_string()], false);
        assert!(!without.contains("native_factories"));
    }

    #[test]
    fn bridge_lib_references_dependency_identifier() {
        let lib = bridge_lib("demo", "demo-plugin", &["DemoPlugin".to_string()], false);
        assert!(lib.contains("demo_plugin::DemoPlugin"));
    }

    #[test]
    fn sync_entry_uses_declared_crate_dir() {
        let root = std::env::temp_dir().join(format!("flick-xtask-{}", std::process::id()));
        let plugin_crate = root.join("plugrepo").join("crates").join("demo");
        std::fs::create_dir_all(&plugin_crate).unwrap();
        std::fs::write(
            plugin_crate.join("Cargo.toml"),
            "[package]\nname = \"demo-plugin\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        let entry = PluginEntry {
            name: "demo".into(),
            path: root.join("plugrepo").display().to_string(),
            crate_dir: Some("crates/demo".into()),
            url: None,
            rev: None,
            branch: None,
            plugins: vec!["DemoPlugin".into()],
            enabled: true,
            native: false,
        };
        let (package, native) = sync_entry(&entry, &root, false).unwrap().expect("should generate bridge");
        assert_eq!(package, "flick-plugin-bridge-demo");
        assert!(!native);
        let manifest = std::fs::read_to_string(
            root.join("plugin-bridges").join(&package).join("Cargo.toml"),
        )
        .unwrap();
        assert!(manifest.contains("demo-plugin = { path = "));
        assert!(manifest.contains("crates/demo"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn replace_marked_is_idempotent() {
        let text = "a\n// BEGIN GENERATED\nold\n// END GENERATED\nb\n";
        let once = replace_marked(text, "// BEGIN GENERATED", "// END GENERATED", "new\n").unwrap();
        let twice = replace_marked(&once, "// BEGIN GENERATED", "// END GENERATED", "new\n").unwrap();
        assert_eq!(once, twice);
        assert!(once.contains("new"));
        assert!(!once.contains("old"));
    }

    #[test]
    fn bridge_dir_name_sanitizes_separators() {
        assert_eq!(bridge_dir_name("a/b"), "flick-plugin-bridge-a-b");
    }
}
