use std::io;

fn main() -> std::process::ExitCode {
    let (mut out, mut err) = (io::stdout().lock(), io::stderr().lock());
    std::process::ExitCode::from(routediff::run_cli(std::env::args_os(), &mut out, &mut err).code())
}
