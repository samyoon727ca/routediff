//! [Council] RouteDiff — replay-verified request diffs for ingress-nginx → Gateway API migrations

pub mod model;

use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;

use crate::model::{Diagnostic, ExitCode, GatewayRef};

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(not(debug_assertions))]
#[cfg(any(
    feature = "mutation-casefold",
    feature = "mutation-segment",
    feature = "mutation-offset",
    feature = "mutation-fidelity",
    feature = "mutation-stale",
    feature = "mutation-re2",
))]
compile_error!("mutation-* features are forbidden in release builds");

/// Returns compile-time active `mutation-*` features (empty in default/release builds).
pub fn active_mutations() -> &'static [&'static str] {
    &[
        #[cfg(all(debug_assertions, feature = "mutation-casefold"))]
        "mutation-casefold",
        #[cfg(all(debug_assertions, feature = "mutation-segment"))]
        "mutation-segment",
        #[cfg(all(debug_assertions, feature = "mutation-offset"))]
        "mutation-offset",
        #[cfg(all(debug_assertions, feature = "mutation-fidelity"))]
        "mutation-fidelity",
        #[cfg(all(debug_assertions, feature = "mutation-stale"))]
        "mutation-stale",
        #[cfg(all(debug_assertions, feature = "mutation-re2"))]
        "mutation-re2",
    ]
}

pub fn format_build_info() -> String {
    let list = match active_mutations() {
        [] => "none".into(),
        ms => ms.join(","),
    };
    format!("routediff {}\nmutations: {list}\n", version())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InventoryArgs {
    pub old_dir: PathBuf,
    pub new_dir: PathBuf,
    pub gateway: Option<GatewayRef>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    BuildInfo,
    Inventory(InventoryArgs),
    PackFetch,
    PackVerify,
}

fn usage(msg: impl Into<String>) -> Diagnostic {
    Diagnostic::usage_error(msg)
}

/// Parses CLI arguments from an `OsString` iterator without panicking on non-UTF-8 input.
pub fn parse_args<I: IntoIterator<Item = OsString>>(args: I) -> Result<Command, Diagnostic> {
    let raw: Vec<String> = args
        .into_iter()
        .skip(1)
        .map(|a| a.into_string().map_err(|_| usage("non-UTF-8 CLI argument")))
        .collect::<Result<_, _>>()?;
    let (first, rest) = raw.split_first().ok_or_else(|| usage("missing command"))?;
    match (first.as_str(), rest) {
        ("--build-info", []) => Ok(Command::BuildInfo),
        ("--build-info", _) => Err(usage("--build-info takes no extra arguments")),
        ("inventory", r) => parse_inventory(r).map(Command::Inventory),
        ("pack", [s]) if s == "fetch" => Ok(Command::PackFetch),
        ("pack", [s]) if s == "verify" => Ok(Command::PackVerify),
        ("pack", []) => Err(usage("missing pack subcommand: fetch or verify")),
        ("pack", [s, ..]) if s == "fetch" || s == "verify" => {
            Err(usage("pack takes no extra args"))
        }
        ("pack", [o, ..]) => Err(usage(format!("unknown pack subcommand `{o}`"))),
        (o, _) => Err(usage(format!("unknown command `{o}`"))),
    }
}

fn parse_inventory(args: &[String]) -> Result<InventoryArgs, Diagnostic> {
    let (mut pos, mut gateway, mut raw, mut it) = (Vec::new(), None, false, args.iter());
    while let Some(arg) = it.next() {
        if !raw && arg == "--" {
            raw = true;
        } else if !raw && (arg == "--gateway" || arg.starts_with("--gateway=")) {
            let v = arg
                .strip_prefix("--gateway=")
                .or_else(|| it.next().map(String::as_str));
            let gw = GatewayRef::parse(v.ok_or_else(|| usage("--gateway requires ns/name"))?)?;
            if gateway.replace(gw).is_some() {
                return Err(usage("duplicate --gateway"));
            }
        } else if !raw && arg.starts_with('-') {
            return Err(usage(format!("unknown option `{arg}`")));
        } else if arg.is_empty() {
            return Err(usage("empty directory path"));
        } else {
            pos.push(PathBuf::from(arg));
        }
    }
    let msg = "usage: routediff inventory <OLD_DIR> <NEW_DIR> [--gateway ns/name]";
    let [old_dir, new_dir]: [PathBuf; 2] = pos.try_into().map_err(|_| usage(msg))?;
    Ok(InventoryArgs {
        old_dir,
        new_dir,
        gateway,
    })
}

fn stub(cmd: &str, slice: &str) -> Result<(), Diagnostic> {
    let msg = format!("`{cmd}` not implemented until {slice}");
    Err(Diagnostic::new(
        "UNIMPLEMENTED",
        ExitCode::Incomplete,
        msg,
        vec![],
    ))
}

/// Fail-closed stub for `routediff inventory` until slices `1a-i-b` and `1a-ii`.
pub fn run_inventory(_args: &InventoryArgs) -> Result<(), Diagnostic> {
    stub("inventory", "1a-i-b/1a-ii")
}

/// Executes the CLI against `args`, writing output to `stdout`/`stderr` and returning an I9 [`ExitCode`].
pub fn run_cli<I: IntoIterator<Item = OsString>>(
    args: I,
    out: &mut impl Write,
    err: &mut impl Write,
) -> ExitCode {
    let res = parse_args(args).and_then(|cmd| match cmd {
        Command::BuildInfo => write!(out, "{}", format_build_info())
            .map_err(|e| Diagnostic::new("IO_ERROR", ExitCode::ModelBug, e.to_string(), vec![])),
        Command::Inventory(inv) => run_inventory(&inv),
        Command::PackFetch => stub("pack fetch", "1c"),
        Command::PackVerify => stub("pack verify", "1c"),
    });
    if let Err(d) = res {
        let _ = writeln!(err, "{d}");
        return d.exit_code;
    }
    ExitCode::Equivalent
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smoke_version() {
        assert_eq!(version(), "0.1.0");
    }
}
