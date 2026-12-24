//! Test-only entry point for the actual CLI. Never link this into release binaries.
//! Use only trusted local scenes under an exclusive GPU lock.
#![cfg(test)]

fn main() -> std::process::ExitCode {
    if std::env::var_os("RT_WITNESS_EXCLUSIVE").as_deref() != Some(std::ffi::OsStr::new("1")) {
        eprintln!("This test requires an exclusive GPU run");
        return std::process::ExitCode::FAILURE;
    }
    if std::env::var_os("SOLIDCRAFT_EXPERIMENTAL_RT").as_deref() == Some(std::ffi::OsStr::new("1")) {
        // SAFETY: this isolated test opts into wgpu's experimental API,
        // including the risk of implementation bugs. Report bugs to wgpu.
        let token = unsafe { wgpu::ExperimentalFeatures::enabled() };
        if !solidcraft_gpu::wavefront::enable_experimental_rt(token) {
            eprintln!("Failed to register the experimental device token");
            return std::process::ExitCode::FAILURE;
        }
    }
    solidcraft_cli::run()
}
