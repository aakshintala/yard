//! The daily harness canary's runner, which `eval/canary.py` builds and calls
//! once per driver: a thin caller of `harness::canary`, which holds the code.

fn main() -> std::process::ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    harness::canary::cli(&args).into()
}
