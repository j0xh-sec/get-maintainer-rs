// SPDX-License-Identifier: GPL-2.0-only
fn main() -> std::process::ExitCode {
    let status = get_maintainer::run(std::env::args_os());
    get_maintainer::flush_stdout();
    std::process::ExitCode::from(status as u8)
}
