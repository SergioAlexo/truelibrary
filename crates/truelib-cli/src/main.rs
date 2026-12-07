//! `truelib` binary: move your DJ library between any DJ software, cues intact.
//!
//! Owning task: T08 (see `docs/plan/tasks/`). T00 provides only a version stub.

// TODO(T08): real CLI (clap), registry wiring, subcommands.
fn main() {
    let version = env!("CARGO_PKG_VERSION");
    if std::env::args()
        .skip(1)
        .any(|a| a == "--version" || a == "-V")
    {
        println!("truelib {version}");
        return;
    }
    println!("truelib {version} (work in progress; no commands yet)");
}
