use pengvin_gpu::vk::dlssg::apex;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static OFFERED: OnceLock<PathBuf> = OnceLock::new();
static ATTACHED: OnceLock<Result<(), String>> = OnceLock::new();

pub fn offer(dir: &Path) {
    if let Ok(abs) = std::path::absolute(dir) {
        let _ = OFFERED.set(abs);
        pengvin_gpu::external::apex::offer();
    }
}

pub fn request(dir: &Path) {
    offer(dir);
    pengvin_gpu::external::apex::request();
}

pub(super) fn offered_dir() -> Option<&'static Path> {
    OFFERED.get().map(PathBuf::as_path)
}

pub fn attach(dir: &Path) -> Result<(), String> {
    ATTACHED.get_or_init(|| apex::install(dir)).clone()
}
