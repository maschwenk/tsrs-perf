// tsrs-only: certified default mode (notes/certified-purity.md).
//
// Default mode prints what typescript-go prints with Go's four checkers. On most programs that output does not depend
// on any checker's history, and the fast engine (every core, locality, stealing) prints the same bytes. So an eligible
// default-mode compilation checks with the fast engine and holds its output. If no history mark fired
// (`tsrs_checker::purity`), the output is certified and printed. If one fired, the output is dropped and the same
// command runs again with `TSRS_CERTIFY=0`, which is today's exact Go-history path:
//
// - sequential (`TSRS_CERTIFY=seq`): the process replaces itself with that command after the fast check (`exec`),
//   so a marked program pays both checks and the peak memory of the larger one;
// - racing (`TSRS_CERTIFY=race`): the Go-history check starts at once as a child process on cores reserved for it,
//   and is killed when the fast check certifies, so a marked program pays about one Go-history check and peak
//   memory is the sum of both.
//
// Only plain `--noEmit`, non-incremental, non-watch compilations without statistics, traces, a named checker
// assignment or an explicit `--fast` are eligible; every other run keeps today's path. It is opt-in
// (`TSRS_CERTIFY=seq` or `race`) until the marks are sound and precise: the stand-in set fires on every catalog
// project and misses a limit that only Go's order reaches (notes/certified-purity.md), so on by default it would
// only add the fallback's cost.
// `TSRS_CERTIFY_REPORT=1` prints the decision and the mark counts to stderr.

use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};

use tsrs_core::CompilerOptions;

use crate::tsc::{CommandLineResult, System};

// The Go-history check's share of the machine when racing: Go's four checkers.
const RACE_RESERVED_CORES: i64 = 4;

pub struct Certify {
    race: Option<(Child, std::thread::JoinHandle<Vec<u8>>)>,
}

fn setting() -> String {
    std::env::var("TSRS_CERTIFY").unwrap_or_default()
}

fn report(text: &str) {
    if std::env::var("TSRS_CERTIFY_REPORT").is_ok_and(|v| v == "1") {
        eprintln!("certify: {text}");
    }
}

fn fallback_command() -> Command {
    let mut command = Command::new(std::env::current_exe().expect("current executable"));
    command.args(std::env::args_os().skip(1)).env("TSRS_CERTIFY", "0");
    command
}

/// Starts a certified compilation when the run is eligible: switches to the fast engine and holds the output.
pub fn begin(sys: &dyn System, options: &CompilerOptions, testing: bool) -> Option<Certify> {
    let setting = setting();
    let parallelism = std::thread::available_parallelism().map_or(1, std::num::NonZero::get) as i64;
    let eligible = !testing
        && (setting == "seq" || setting == "race")
        && !tsrs_core::NO_THREADS
        && !tsrs_core::fast::explicit()
        && !tsrs_compiler::checker_assignment_named()
        && options.no_emit.is_true()
        && !options.is_incremental()
        && !options.diagnostics_enabled()
        && options.generate_trace.is_empty()
        && !options.single_threaded.is_true()
        && parallelism > 4;
    if !eligible {
        return None;
    }
    let race = if setting == "race" {
        let mut child =
            fallback_command().stdin(Stdio::null()).stdout(Stdio::piped()).spawn().ok()?;
        let mut stdout = child.stdout.take()?;
        let reader = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = stdout.read_to_end(&mut bytes);
            bytes
        });
        tsrs_compiler::reserve_cores(RACE_RESERVED_CORES);
        Some((child, reader))
    } else {
        None
    };
    tsrs_core::fast::set_enabled(true);
    tsrs_core::compat::set_go_compatible_history(false);
    tsrs_compiler::purity::reset();
    sys.hold_output();
    Some(Certify { race })
}

/// Ends a certified compilation: prints the held output when no mark fired, else hands over to the Go-history check.
pub fn finish(
    sys: &dyn System,
    certify: Option<Certify>,
    result: CommandLineResult,
) -> CommandLineResult {
    let counts = tsrs_compiler::purity::counts();
    let fired: Vec<String> =
        counts.iter().filter(|&&(_, c)| c > 0).map(|&(n, c)| format!("{n}={c}")).collect();
    let Some(certify) = certify else {
        report(&format!("not eligible ({})", fired.join(" ")));
        return result;
    };
    if !tsrs_compiler::purity::fired() {
        report(&format!("certified ({})", fired.join(" ")));
        if let Some((mut child, _)) = certify.race {
            let _ = child.kill();
            let _ = child.wait();
        }
        sys.release_output(true);
        return result;
    }
    report(&format!("marked, falling back ({})", fired.join(" ")));
    sys.release_output(false);
    if let Some((mut child, reader)) = certify.race {
        let bytes = reader.join().unwrap_or_default();
        let status = child.wait().ok().and_then(|s| s.code()).unwrap_or(1);
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(&bytes);
        let _ = out.flush();
        std::process::exit(status);
    }
    let mut command = fallback_command();
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Only returns on failure.
        let err = command.exec();
        eprintln!("certify: cannot run the Go-history check: {err}");
        std::process::exit(1);
    }
    #[cfg(not(unix))]
    {
        let status = command.status().ok().and_then(|s| s.code()).unwrap_or(1);
        std::process::exit(status);
    }
}
