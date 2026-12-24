//! Test-only entry point for the actual CLI. Never link this into release binaries.
//! Use only trusted local scenes under an exclusive GPU lock.
#![cfg(test)]

mod test_device;

fn main() -> std::process::ExitCode {
    if !test_device::register() {
        return std::process::ExitCode::FAILURE;
    }
    solidcraft_cli::run()
}
