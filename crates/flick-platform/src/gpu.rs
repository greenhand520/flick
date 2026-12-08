//! GPU 选择结果的跨平台契约。

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuVendor {
    Amd,
    Nvidia,
    Intel,
}

impl GpuVendor {
    pub fn name(self) -> &'static str {
        match self {
            GpuVendor::Amd => "amd",
            GpuVendor::Nvidia => "nvidia",
            GpuVendor::Intel => "intel",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionSource {
    Integrated,
    Display,
    Override,
    Fallback,
}

#[derive(Debug, Clone)]
pub struct GpuSelection {
    pub vendor: Option<GpuVendor>,
    pub source: SelectionSource,
    pub applied: bool,
    pub notes: Vec<String>,
    pub env: Vec<(String, String)>,
}

pub trait GpuSelector: Send + Sync {
    fn apply_gpu_selection(&self) -> GpuSelection;
}
