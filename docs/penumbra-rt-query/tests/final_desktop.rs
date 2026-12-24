//! Test-only entry point for the actual desktop application. Never link this into release binaries.
//! Use only trusted local scenes under an exclusive GPU lock.
#![cfg(test)]

mod test_device;

fn main() -> std::process::ExitCode {
    if !test_device::register() {
        return std::process::ExitCode::FAILURE;
    }
    if let Err(error) = solidcraft::run() {
        eprintln!("{error}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}
