//! RouteDiff CLI entrypoint.

use routediff::model::{InputDiagnostic as Diag, Result};
use routediff::{build_info, run_inventory, ExitCode, GatewayRef};
use std::path::PathBuf;

const USAGE: &str = "Usage:\n  routediff --build-info\n  routediff inventory <OLD_DIR> <NEW_DIR> [--gateway <ns/name>]\n  routediff pack fetch\n  routediff pack verify";

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = run_cli(&args).unwrap_or_else(|d| {
        eprintln!("{d}");
        if d.code == "CLI_USAGE" {
            eprintln!("{USAGE}");
        }
        ExitCode::UsageOrInputError
    });
    std::process::ExitCode::from(code as u8)
}

fn run_cli(args: &[String]) -> Result<ExitCode> {
    match args {
        [f] if f == "--build-info" => {
            println!("{}", build_info());
            Ok(ExitCode::Equivalent)
        }
        [f] if f == "--help" || f == "-h" => {
            println!("{USAGE}");
            Ok(ExitCode::Equivalent)
        }
        [cmd, rest @ ..] if cmd == "inventory" => handle_inventory(rest),
        [cmd, sub] if cmd == "pack" && (sub == "fetch" || sub == "verify") => {
            eprintln!("error[PACK_UNIMPLEMENTED]: `pack {sub}` is fail-closed until slice 1c");
            Ok(ExitCode::InternalError)
        }
        [cmd, ..] if cmd == "pack" => Err(Diag::usage("expected `pack fetch|verify`")),
        [] => Err(Diag::usage("missing command")),
        [other, ..] => Err(Diag::usage(format!("unknown command `{other}`"))),
    }
}

fn handle_inventory(args: &[String]) -> Result<ExitCode> {
    let (mut pos, mut gw, mut it) = (Vec::new(), None, args.iter());
    let mut set_gw = |v: &str| {
        let g = GatewayRef::parse(v)?;
        gw.replace(g)
            .map_or(Ok(()), |_| Err(Diag::usage("duplicate --gateway")))
    };
    while let Some(arg) = it.next() {
        if arg == "--" {
            pos.extend(it.map(PathBuf::from));
            break;
        } else if let Some(v) = arg.strip_prefix("--gateway=") {
            set_gw(v)?;
        } else if arg == "--gateway" {
            set_gw(it.next().ok_or_else(|| Diag::usage("missing --gateway"))?)?;
        } else if arg.starts_with('-') {
            return Err(Diag::usage(format!("unknown flag `{arg}`")));
        } else {
            pos.push(PathBuf::from(arg));
        }
    }
    if pos.len() != 2 {
        return Err(Diag::usage("expected <OLD_DIR> and <NEW_DIR>"));
    }
    let res = run_inventory(&pos[0], &pos[1], gw)?;
    println!("{}", serde_json::to_string_pretty(&res).expect("JSON"));
    Ok(ExitCode::Equivalent)
}
