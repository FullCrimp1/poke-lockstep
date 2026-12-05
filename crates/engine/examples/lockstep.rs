//! The Showdown driver's battle format, answered by this engine instead of Showdown: a battle job
//! (or a batch of them) on stdin, the state dumps and decisions after every step on stdout, in
//! the JSON tools/showdown-driver/driver.js writes. With `--compare`, two such outputs (from any
//! engines) compared dump by dump.
//!
//!     cargo run --release -p poke-lockstep-sleek --example lockstep < job.json > ours.json
//!     node tools/showdown-driver/driver.js < job.json > showdown.json
//!     cargo run --release -p poke-lockstep-sleek --example lockstep -- --compare ours.json showdown.json
//!
//! `--compare A B [--ignore PATH]...` prints the first difference of each battle (PATH as in
//! poke_lockstep_api::dump::first_difference: `sides/*/pokemon/*/volatiles`) and exits 1 if any battle
//! differs. The input and output shapes are in docs/driver-protocol.md.

use poke_lockstep_api::job;
use poke_lockstep_sleek::battle::Battle;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(match args.first().map(String::as_str) {
        None => play(),
        Some("--compare") => compare(&args[1..]),
        Some(_) => {
            eprintln!(
                "usage: lockstep < job.json | lockstep --compare A.json B.json [--ignore PATH]..."
            );
            2
        }
    })
}

fn play() -> i32 {
    let input = std::io::read_to_string(std::io::stdin()).expect("stdin reads");
    match job::play_json::<Battle>(&input) {
        Ok(out) => {
            println!("{out}");
            0
        }
        Err(e) => {
            eprintln!("FAILED: {e}");
            2
        }
    }
}

fn compare(args: &[String]) -> i32 {
    let (files, rest) = args.split_at(args.len().min(2));
    if files.len() < 2 || rest.len() % 2 != 0 || rest.chunks(2).any(|c| c[0] != "--ignore") {
        eprintln!("usage: lockstep --compare A.json B.json [--ignore PATH]...");
        return 2;
    }
    let ignore: Vec<&str> = rest.chunks(2).map(|c| c[1].as_str()).collect();
    let read = |path: &str| {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        job::runs_from_json(&text).map_err(|e| format!("{path}: {e}"))
    };
    let (left, right) = match (read(&files[0]), read(&files[1])) {
        (Ok(l), Ok(r)) => (l, r),
        (Err(e), _) | (_, Err(e)) => {
            eprintln!("FAILED: {e}");
            return 2;
        }
    };
    if left.len() != right.len() {
        eprintln!("FAILED: {} battles != {} battles", left.len(), right.len());
        return 1;
    }
    let mut differing = 0;
    for (i, (l, r)) in left.iter().zip(&right).enumerate() {
        if let Some(d) = job::first_run_difference(l, r, &ignore) {
            differing += 1;
            if differing <= 20 {
                println!("battle {i}: {d}");
            }
        }
    }
    if differing > 0 {
        println!("FAILED: {differing} of {} battles differ", left.len());
        1
    } else {
        println!("{} of {} battles the same", left.len(), left.len());
        0
    }
}
