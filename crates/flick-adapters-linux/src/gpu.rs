//! GPU 驱动按需加载：启动时挑出目标 GPU，并生成最小驱动环境变量。

use std::fs;
use std::path::Path;

/// 目标 GPU 厂商。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuVendor {
    Amd,
    Nvidia,
    Intel,
}

impl GpuVendor {
    /// 厂商小写名称（用于日志与匹配）。
    pub fn name(self) -> &'static str {
        match self {
            GpuVendor::Amd => "amd",
            GpuVendor::Nvidia => "nvidia",
            GpuVendor::Intel => "intel",
        }
    }
}

/// 目标 GPU 的选择依据。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionSource {
    /// 由核显判定得出。
    Integrated,
    /// 无核显时跟随接了内置屏（或 boot_vga）的卡。
    Display,
    /// 由环境变量覆盖。
    Override,
    /// 无法判定，回退加载全部。
    Fallback,
}

/// GPU 驱动选择结果（供日志与测试断言）。
#[derive(Debug, Clone)]
pub struct GpuSelection {
    /// 选中的厂商；`None` 表示不做限制。
    pub vendor: Option<GpuVendor>,
    /// 选择依据。
    pub source: SelectionSource,
    /// 是否真的需要设置环境变量。
    pub applied: bool,
    /// 诊断备注（失败原因等）。
    pub notes: Vec<String>,
    /// 待设置的环境变量键值对。
    pub env: Vec<(String, String)>,
}

/// 单张 DRM 卡的关键属性。
struct CardInfo {
    /// PCI vendor id，例如 0x1002。
    vendor: u16,
    /// 是否判定为核显。
    integrated: bool,
    /// 是否有已连接的内置屏（eDP/LVDS/DSI）。
    has_internal_display: bool,
    /// 是否为 boot VGA 设备。
    boot_vga: bool,
}

fn read_hex_u16(path: &Path) -> Option<u16> {
    let raw = fs::read_to_string(path).ok()?;
    let s = raw.trim();
    let s = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")).unwrap_or(s);
    u16::from_str_radix(s, 16).ok()
}

fn read_u64(path: &Path) -> Option<u64> {
    fs::read_to_string(path).ok()?.trim().parse::<u64>().ok()
}

fn is_card_name(name: &str) -> bool {
    match name.strip_prefix("card") {
        Some(rest) => !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()),
        None => false,
    }
}

fn vendor_of(vendor: u16) -> Option<GpuVendor> {
    match vendor {
        0x1002 => Some(GpuVendor::Amd),
        0x10de => Some(GpuVendor::Nvidia),
        0x8086 => Some(GpuVendor::Intel),
        _ => None,
    }
}

/// 判定是否核显：Intel 视为核显；AMD 用 VRAM≤2GiB 且 GTT≥2×VRAM 判 APU。
fn is_integrated(vendor: u16, vram: Option<u64>, gtt: Option<u64>) -> bool {
    const GIB: u64 = 1024 * 1024 * 1024;
    match vendor {
        0x8086 => true,
        0x1002 => match (vram, gtt) {
            (Some(vram), Some(gtt)) => vram <= 2 * GIB && gtt >= vram.saturating_mul(2),
            _ => false,
        },
        _ => false,
    }
}

fn has_internal_display(drm_root: &Path, card: &str) -> bool {
    let Ok(entries) = fs::read_dir(drm_root) else {
        return false;
    };
    let prefix = format!("{card}-");
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(connector) = name.strip_prefix(&prefix) else {
            continue;
        };
        let lower = connector.to_ascii_lowercase();
        let internal =
            lower.starts_with("edp") || lower.starts_with("lvds") || lower.starts_with("dsi");
        if !internal {
            continue;
        }
        let status = fs::read_to_string(entry.path().join("status")).unwrap_or_default();
        if status.trim() == "connected" {
            return true;
        }
    }
    false
}

/// 扫描 DRM 目录，读取所有 `cardN` 的属性。
fn read_cards(drm_root: &Path) -> Vec<CardInfo> {
    let mut cards = Vec::new();
    let Ok(entries) = fs::read_dir(drm_root) else {
        return cards;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !is_card_name(&name) {
            continue;
        }
        let device = entry.path().join("device");
        let Some(vendor) = read_hex_u16(&device.join("vendor")) else {
            continue;
        };
        let vram = read_u64(&device.join("mem_info_vram_total"));
        let gtt = read_u64(&device.join("mem_info_gtt_total"));
        let boot_vga = read_u64(&device.join("boot_vga")).map(|v| v == 1).unwrap_or(false);
        cards.push(CardInfo {
            vendor,
            integrated: is_integrated(vendor, vram, gtt),
            has_internal_display: has_internal_display(drm_root, &name),
            boot_vga,
        });
    }
    cards
}

/// 在若干卡中挑出目标厂商与选择依据。
fn detect_target(
    cards: &[CardInfo],
    override_vendor: Option<&str>,
) -> (Option<GpuVendor>, SelectionSource, Vec<String>) {
    let mut notes = Vec::new();
    if let Some(raw) = override_vendor {
        let vendor = match raw.to_ascii_lowercase().as_str() {
            "amd" => Some(GpuVendor::Amd),
            "nvidia" => Some(GpuVendor::Nvidia),
            "intel" => Some(GpuVendor::Intel),
            other => {
                notes.push(format!("unknown FLICK_GPU_VENDOR={other}"));
                None
            }
        };
        return (vendor, SelectionSource::Override, notes);
    }
    if cards.len() <= 1 {
        notes.push(format!("only {} gpu(s); no restriction", cards.len()));
        return (None, SelectionSource::Fallback, notes);
    }
    if let Some(card) = cards.iter().find(|c| c.integrated) {
        notes.push(format!("integrated gpu vendor=0x{:04x}", card.vendor));
        return (vendor_of(card.vendor), SelectionSource::Integrated, notes);
    }
    if let Some(card) = cards.iter().find(|c| c.has_internal_display) {
        notes.push(format!("display gpu vendor=0x{:04x}", card.vendor));
        return (vendor_of(card.vendor), SelectionSource::Display, notes);
    }
    if let Some(card) = cards.iter().find(|c| c.boot_vga) {
        notes.push(format!("boot_vga gpu vendor=0x{:04x}", card.vendor));
        return (vendor_of(card.vendor), SelectionSource::Display, notes);
    }
    notes.push("no gpu matched; loading all".to_string());
    (None, SelectionSource::Fallback, notes)
}

/// 读取一个清单目录下所有 json 的 `ICD.library_path`，按文件路径排序保证确定性。
fn manifest_library_paths(dir: &Path) -> Vec<(std::path::PathBuf, String)> {
    let mut result = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return result;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) else {
            continue;
        };
        if let Some(library_path) = value
            .get("ICD")
            .and_then(|icd| icd.get("library_path"))
            .and_then(|v| v.as_str())
        {
            result.push((path, library_path.to_string()));
        }
    }
    result.sort_by(|a, b| a.0.cmp(&b.0));
    result
}

/// Vulkan 清单按厂商匹配（AMD 的库名可能含 radeon 或 amd）。
fn vulkan_matches(library_path: &str, vendor: GpuVendor) -> bool {
    let lower = library_path.to_ascii_lowercase();
    match vendor {
        GpuVendor::Amd => lower.contains("radeon") || lower.contains("amd"),
        GpuVendor::Nvidia => lower.contains("nvidia"),
        GpuVendor::Intel => lower.contains("intel"),
    }
}

/// EGL 厂商库按厂商匹配（AMD/Intel 共用 mesa）。
fn egl_matches(library_path: &str, vendor: GpuVendor) -> bool {
    let lower = library_path.to_ascii_lowercase();
    match vendor {
        GpuVendor::Amd | GpuVendor::Intel => lower.contains("mesa"),
        GpuVendor::Nvidia => lower.contains("nvidia"),
    }
}

/// 为指定厂商拼出最小环境变量；找不到 Vulkan 清单则返回 None（调用方需回退）。
fn build_env(
    vendor: GpuVendor,
    icd_dir: &Path,
    egl_dir: &Path,
    notes: &mut Vec<String>,
) -> Option<Vec<(String, String)>> {
    let vulkan: Vec<String> = manifest_library_paths(icd_dir)
        .into_iter()
        .filter(|(_, lib)| vulkan_matches(lib, vendor))
        .map(|(path, _)| path.to_string_lossy().to_string())
        .collect();
    if vulkan.is_empty() {
        notes.push(format!("no vulkan icd found for {}", vendor.name()));
        return None;
    }
    let joined = vulkan.join(":");
    let mut env = vec![
        ("VK_DRIVER_FILES".to_string(), joined.clone()),
        ("VK_ICD_FILENAMES".to_string(), joined),
    ];
    let egl: Vec<String> = manifest_library_paths(egl_dir)
        .into_iter()
        .filter(|(_, lib)| egl_matches(lib, vendor))
        .map(|(path, _)| path.to_string_lossy().to_string())
        .collect();
    if !egl.is_empty() {
        env.push(("__EGL_VENDOR_LIBRARY_FILENAMES".to_string(), egl.join(":")));
    }
    let glx = match vendor {
        GpuVendor::Amd | GpuVendor::Intel => "mesa",
        GpuVendor::Nvidia => "nvidia",
    };
    env.push(("__GLX_VENDOR_LIBRARY_NAME".to_string(), glx.to_string()));
    Some(env)
}

/// 判断是否被环境变量显式关闭（`FLICK_GPU_VENDOR=all` 或 `FLICK_GPU_SELECT=0`）。
fn selection_disabled(override_vendor: Option<&str>, select: Option<&str>) -> bool {
    matches!(override_vendor, Some("all")) || matches!(select, Some("0"))
}

/// 纯函数：读目录判定目标厂商并拼出环境变量，不产生副作用。
fn plan_selection(
    drm_root: &Path,
    icd_dir: &Path,
    egl_dir: &Path,
    override_vendor: Option<&str>,
) -> GpuSelection {
    let cards = read_cards(drm_root);
    let (vendor, source, mut notes) = detect_target(&cards, override_vendor);
    let mut selection = GpuSelection {
        vendor,
        source,
        applied: false,
        notes: Vec::new(),
        env: Vec::new(),
    };
    let Some(vendor) = vendor else {
        selection.notes = notes;
        return selection;
    };
    match build_env(vendor, icd_dir, egl_dir, &mut notes) {
        Some(env) => {
            selection.applied = true;
            selection.env = env;
            selection.notes = notes;
            selection
        }
        None => {
            selection.vendor = None;
            selection.source = SelectionSource::Fallback;
            selection.notes = notes;
            selection
        }
    }
}

/// 读取环境变量覆盖，检测 GPU，并在需要时设置驱动选择环境变量。
pub fn apply_gpu_selection() -> GpuSelection {
    let override_vendor = std::env::var("FLICK_GPU_VENDOR").ok();
    let select = std::env::var("FLICK_GPU_SELECT").ok();
    if selection_disabled(override_vendor.as_deref(), select.as_deref()) {
        return GpuSelection {
            vendor: None,
            source: SelectionSource::Override,
            applied: false,
            notes: vec!["gpu selection disabled".to_string()],
            env: Vec::new(),
        };
    }
    let selection = plan_selection(
        Path::new("/sys/class/drm"),
        Path::new("/usr/share/vulkan/icd.d"),
        Path::new("/usr/share/glvnd/egl_vendor.d"),
        override_vendor.as_deref(),
    );
    if selection.applied {
        // 安全：本函数在进程启动最早期、单线程调用，尚无线程并发读取环境变量。
        for (key, value) in &selection.env {
            unsafe { std::env::set_var(key, value) };
        }
    }
    selection
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    fn scratch(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("flick-gpu-{}-{}", std::process::id(), tag));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn write(path: &Path, contents: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, contents).unwrap();
    }

    /// 伪造一张 DRM 卡：vendor 十六进制、可选 (vram,gtt)、boot_vga。
    fn make_card(drm: &Path, name: &str, vendor: &str, mem: Option<(u64, u64)>, boot_vga: u8) {
        let dev = drm.join(name).join("device");
        write(&dev.join("vendor"), vendor);
        write(&dev.join("device"), "0x0000");
        write(&dev.join("boot_vga"), &boot_vga.to_string());
        if let Some((vram, gtt)) = mem {
            write(&dev.join("mem_info_vram_total"), &vram.to_string());
            write(&dev.join("mem_info_gtt_total"), &gtt.to_string());
        }
    }

    fn connector(drm: &Path, name: &str, status: &str) {
        write(&drm.join(name).join("status"), status);
    }

    #[test]
    fn integrated_intel_is_preferred() {
        let drm = scratch("intel");
        make_card(&drm, "card0", "0x8086", None, 0);
        make_card(&drm, "card1", "0x10de", None, 1);
        let cards = read_cards(&drm);
        let (vendor, source, _) = detect_target(&cards, None);
        assert_eq!(vendor, Some(GpuVendor::Intel));
        assert_eq!(source, SelectionSource::Integrated);
    }

    #[test]
    fn amd_apu_detected_as_integrated() {
        let drm = scratch("apu");
        make_card(&drm, "card0", "0x10de", None, 0);
        make_card(&drm, "card1", "0x1002", Some((536_870_912, 16_391_151_616)), 1);
        let cards = read_cards(&drm);
        let (vendor, source, _) = detect_target(&cards, None);
        assert_eq!(vendor, Some(GpuVendor::Amd));
        assert_eq!(source, SelectionSource::Integrated);
    }

    #[test]
    fn amd_discrete_uses_boot_vga_as_display() {
        let drm = scratch("discrete");
        let gib = 1024u64 * 1024 * 1024;
        make_card(&drm, "card0", "0x1002", Some((8 * gib, 8 * gib)), 1);
        make_card(&drm, "card1", "0x10de", None, 0);
        let cards = read_cards(&drm);
        let (vendor, source, _) = detect_target(&cards, None);
        assert_eq!(vendor, Some(GpuVendor::Amd));
        assert_eq!(source, SelectionSource::Display);
    }

    #[test]
    fn internal_display_used_when_no_integrated() {
        let drm = scratch("display");
        make_card(&drm, "card0", "0x10de", None, 0);
        make_card(&drm, "card1", "0x10de", None, 0);
        connector(&drm, "card0-eDP-1", "connected");
        let cards = read_cards(&drm);
        let (vendor, source, _) = detect_target(&cards, None);
        assert_eq!(vendor, Some(GpuVendor::Nvidia));
        assert_eq!(source, SelectionSource::Display);
    }

    #[test]
    fn single_gpu_is_not_restricted() {
        let drm = scratch("single");
        make_card(&drm, "card0", "0x1002", Some((536_870_912, 16_391_151_616)), 1);
        let cards = read_cards(&drm);
        let (vendor, source, _) = detect_target(&cards, None);
        assert_eq!(vendor, None);
        assert_eq!(source, SelectionSource::Fallback);
    }

    #[test]
    fn override_vendor_wins() {
        let drm = scratch("override");
        make_card(&drm, "card0", "0x8086", None, 0);
        make_card(&drm, "card1", "0x10de", None, 1);
        let cards = read_cards(&drm);
        let (vendor, source, _) = detect_target(&cards, Some("nvidia"));
        assert_eq!(vendor, Some(GpuVendor::Nvidia));
        assert_eq!(source, SelectionSource::Override);
    }

    fn make_icd(dir: &Path, file: &str, library_path: &str) {
        write(
            &dir.join(file),
            &format!("{{\"file_format_version\":\"1.0.1\",\"ICD\":{{\"library_path\":\"{library_path}\"}}}}"),
        );
    }

    #[test]
    fn plan_sets_vulkan_and_glx_for_amd() {
        let root = scratch("plan-amd");
        let drm = root.join("drm");
        let icd = root.join("icd.d");
        let egl = root.join("egl_vendor.d");
        make_card(&drm, "card0", "0x10de", None, 0);
        make_card(&drm, "card1", "0x1002", Some((536_870_912, 16_391_151_616)), 1);
        make_icd(&icd, "radeon_icd.json", "libvulkan_radeon.so");
        make_icd(&icd, "nvidia_icd.json", "libGLX_nvidia.so.0");
        make_icd(&egl, "50_mesa.json", "libEGL_mesa.so.0");
        make_icd(&egl, "10_nvidia.json", "libEGL_nvidia.so.0");

        let selection = plan_selection(&drm, &icd, &egl, None);
        assert!(selection.applied);
        assert_eq!(selection.vendor, Some(GpuVendor::Amd));
        let get = |key: &str| {
            selection
                .env
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())
        };
        assert!(get("VK_DRIVER_FILES").unwrap().ends_with("radeon_icd.json"));
        assert!(get("VK_ICD_FILENAMES").unwrap().ends_with("radeon_icd.json"));
        assert!(get("__EGL_VENDOR_LIBRARY_FILENAMES").unwrap().ends_with("50_mesa.json"));
        assert_eq!(get("__GLX_VENDOR_LIBRARY_NAME").as_deref(), Some("mesa"));
    }

    #[test]
    fn missing_vulkan_listing_falls_back() {
        let root = scratch("plan-missing");
        let drm = root.join("drm");
        let icd = root.join("icd.d");
        let egl = root.join("egl_vendor.d");
        make_card(&drm, "card0", "0x10de", None, 0);
        make_card(&drm, "card1", "0x1002", Some((536_870_912, 16_391_151_616)), 1);
        make_icd(&icd, "nvidia_icd.json", "libGLX_nvidia.so.0");

        let selection = plan_selection(&drm, &icd, &egl, None);
        assert!(!selection.applied);
        assert!(selection.env.is_empty());
        assert_eq!(selection.source, SelectionSource::Fallback);
        assert_eq!(selection.vendor, None);
    }

    #[test]
    fn single_gpu_produces_no_env() {
        let root = scratch("plan-single");
        let drm = root.join("drm");
        let icd = root.join("icd.d");
        let egl = root.join("egl_vendor.d");
        make_card(&drm, "card0", "0x1002", Some((536_870_912, 16_391_151_616)), 1);
        make_icd(&icd, "radeon_icd.json", "libvulkan_radeon.so");

        let selection = plan_selection(&drm, &icd, &egl, None);
        assert!(!selection.applied);
        assert!(selection.env.is_empty());
    }

    #[test]
    fn explicit_disable() {
        assert!(selection_disabled(Some("all"), None));
        assert!(selection_disabled(None, Some("0")));
        assert!(!selection_disabled(None, None));
        assert!(!selection_disabled(Some("amd"), None));
    }
}
