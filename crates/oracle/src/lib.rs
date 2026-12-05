//! Runs battles in the pinned Pokémon Showdown, the correctness oracle.
//!
//! This spawns `tools/showdown-driver/driver.js` in Bun (or Node where Bun is not installed), so a
//! JavaScript runtime and a built Showdown are required: run `scripts/setup-showdown.sh` once.
//! Set `NODE` to use a particular runtime binary (`NODE=node` for Node, which Showdown supports
//! officially; Bun gave identical results on every comparison so far and runs ~25% faster).
//!
//! [`run_batch_cached`] keeps each battle's result on disk (see its docs), for tests whose battles
//! do not change from run to run.
//!
//! Two Showdown pins: every function runs the [`Pin`] of the crate that
//! calls it, `crates/engine-all` against `vendor/showdown-all` and everything else against
//! `vendor/pokemon-showdown`.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use poke_lockstep_api::{BattleSetup, Choice, Decision, PokemonSet, StateDump};
use serde::{Deserialize, Serialize};

/// What Showdown produced for one battle: the driver's output, a [`poke_lockstep_api::job::Run`].
pub type OracleRun = poke_lockstep_api::job::Run;

/// One battle to run: a setup and the choices for each decision point.
pub use poke_lockstep_api::job::Job;

#[derive(Serialize)]
struct Input<'a> {
    setup: &'a BattleSetup,
    choices: &'a [[Option<Choice>; 2]],
}

#[derive(Serialize)]
struct BatchInput<'a> {
    batch: &'a [Job],
}

#[derive(Deserialize)]
struct BatchOutput {
    results: Vec<OracleRun>,
}

/// A team for Showdown's validator.
#[derive(Debug, Clone, Serialize)]
pub struct ValidateJob {
    /// Showdown format id.
    pub format: String,
    #[serde(flatten)]
    pub team: TeamInput,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TeamInput {
    /// Our sets.
    Team(Vec<PokemonSet>),
    /// A team in Showdown's export format, read by Showdown's own `Teams.import`.
    Text(String),
}

/// What Showdown's validator said about a team.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Validated {
    /// Why the team is not legal in the format, or `None` if it is.
    pub problems: Option<Vec<String>>,
    /// The team as the validator left it (a Mega forme becomes its base forme, the level is
    /// adjusted), whether or not it had problems.
    pub team: Vec<PokemonSet>,
}

#[derive(Serialize)]
struct ValidateInput<'a> {
    validate: &'a [ValidateJob],
}

#[derive(Deserialize)]
struct ValidateOutput {
    validated: Vec<Validated>,
}

/// The Showdown builds the engines are checked against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pin {
    /// `vendor/pokemon-showdown`: crates/engine (sleek), the Champions data and everything else.
    Sleek,
    /// `vendor/showdown-all`: crates/engine-all and its data (`data/all/`).
    All,
}

impl Pin {
    /// The pin of the source file a call comes from: a file under a directory named `engine-all`
    /// (crates/engine-all's sources, tests and examples) runs [`Pin::All`], any other
    /// [`Pin::Sleek`]. Every public function of this crate is `#[track_caller]` and passes its
    /// caller's location here, so a test needs no setting to reach its engine's Showdown.
    #[track_caller]
    pub fn of_caller() -> Pin {
        Pin::of_file(std::panic::Location::caller().file())
    }

    fn of_file(file: &str) -> Pin {
        if Path::new(file)
            .components()
            .any(|c| c.as_os_str() == "engine-all")
        {
            Pin::All
        } else {
            Pin::Sleek
        }
    }

    /// The submodule's path in the repository.
    pub fn dir(self) -> &'static str {
        match self {
            Pin::Sleek => "vendor/pokemon-showdown",
            Pin::All => "vendor/showdown-all",
        }
    }

    fn index(self) -> usize {
        match self {
            Pin::Sleek => 0,
            Pin::All => 1,
        }
    }
}

/// Why the oracle could not run.
#[derive(Debug)]
pub enum OracleError {
    /// Node could not be started or the driver crashed.
    Driver(String),
    /// The driver's output was not the expected JSON.
    Output(String),
}

impl std::fmt::Display for OracleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OracleError::Driver(m) => write!(
                f,
                "Showdown driver failed: {m} (has scripts/setup-showdown.sh been run?)"
            ),
            OracleError::Output(m) => write!(f, "Showdown driver output was not understood: {m}"),
        }
    }
}

impl std::error::Error for OracleError {}

fn driver_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tools/showdown-driver/driver.js")
}

/// Runs one battle in Showdown with the given choices, one pair per decision point.
#[track_caller]
pub fn run(setup: &BattleSetup, choices: &[[Option<Choice>; 2]]) -> Result<OracleRun, OracleError> {
    call(Pin::of_caller(), &Input { setup, choices })
}

/// Runs many battles in one Node process; results are in the same order as `jobs`.
#[track_caller]
pub fn run_batch(jobs: &[Job]) -> Result<Vec<OracleRun>, OracleError> {
    run_batch_on(Pin::of_caller(), jobs)
}

fn run_batch_on(pin: Pin, jobs: &[Job]) -> Result<Vec<OracleRun>, OracleError> {
    let output: BatchOutput = call(pin, &BatchInput { batch: jobs })?;
    if output.results.len() != jobs.len() {
        return Err(OracleError::Output(format!(
            "{} results for {} jobs",
            output.results.len(),
            jobs.len()
        )));
    }
    Ok(output.results)
}

/// Runs Showdown's team validator on each job, in one process; results are in the same order.
#[track_caller]
pub fn validate(jobs: &[ValidateJob]) -> Result<Vec<Validated>, OracleError> {
    let output: ValidateOutput = call(Pin::of_caller(), &ValidateInput { validate: jobs })?;
    if output.validated.len() != jobs.len() {
        return Err(OracleError::Output(format!(
            "{} results for {} teams",
            output.validated.len(),
            jobs.len()
        )));
    }
    Ok(output.validated)
}

/// A team to draw from Showdown's generator for a random format.
#[derive(Debug, Clone, Serialize)]
pub struct RandomTeamJob {
    /// Showdown format id of a random format (Random Battle, Battle Factory, Challenge Cup, ...).
    pub format: String,
    /// The generator's own Gen 5 seed, apart from any battle's: the same seed, the same team.
    pub seed: [u16; 4],
}

#[derive(Serialize)]
struct RandomTeamsInput<'a> {
    randteams: &'a [RandomTeamJob],
}

#[derive(Deserialize)]
struct RandomTeamsOutput {
    teams: Vec<Vec<PokemonSet>>,
}

/// Draws one team per job from Showdown's generator, in one process; teams are in the same order.
#[track_caller]
pub fn random_teams(jobs: &[RandomTeamJob]) -> Result<Vec<Vec<PokemonSet>>, OracleError> {
    let output: RandomTeamsOutput = call(Pin::of_caller(), &RandomTeamsInput { randteams: jobs })?;
    if output.teams.len() != jobs.len() {
        return Err(OracleError::Output(format!(
            "{} teams for {} jobs",
            output.teams.len(),
            jobs.len()
        )));
    }
    Ok(output.teams)
}

/// Like [`run_batch`], but each battle's result is kept in a cache directory and reused while its
/// input and the oracle are unchanged, so only new or changed battles reach Showdown. Showdown is
/// deterministic for a given input (seeded or forced draws), which the comparison tests rely on
/// anyway.
///
/// An entry is keyed by the battle's input JSON and a stamp of the oracle: the driver script, the
/// Node version, and the path, size and modification time of every file in Showdown's `dist`, so
/// a rebuild or a new pin invalidates everything. Each entry stores its full input, compared on
/// reading, so a hash collision cannot return the wrong battle.
///
/// Entries live in `results-<stamp>` under the cache directory, and the other stamps' entries are
/// removed when a new stamp is first used.
/// The cache is `target/oracle-cache` in the workspace, or `ORACLE_CACHE=<dir>`; `ORACLE_CACHE=off`
/// runs every battle in Showdown. [`Pin::All`] keeps its entries in the `engine-all` folder
/// inside it, so the two pins never remove each other's.
#[track_caller]
pub fn run_batch_cached(jobs: &[Job]) -> Result<Vec<OracleRun>, OracleError> {
    let pin = Pin::of_caller();
    match cache_dir() {
        Some(dir) => run_batch_cached_on(pin, &dir, jobs),
        None => run_batch_on(pin, jobs),
    }
}

/// The cache directory: `ORACLE_CACHE`, or `target/oracle-cache` in the workspace when it is
/// unset or empty; `None` for `ORACLE_CACHE=off`.
fn cache_dir() -> Option<PathBuf> {
    match std::env::var("ORACLE_CACHE") {
        Ok(v) if v == "off" => None,
        Ok(v) if !v.is_empty() => Some(PathBuf::from(v)),
        _ => Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/oracle-cache")),
    }
}

/// A pin's own folder in the cache directory `dir`.
fn pin_cache(pin: Pin, dir: &Path) -> PathBuf {
    match pin {
        Pin::Sleek => dir.to_path_buf(),
        Pin::All => dir.join("engine-all"),
    }
}

/// [`run_batch_cached`] with the cache in `dir`.
#[track_caller]
pub fn run_batch_cached_in(dir: &Path, jobs: &[Job]) -> Result<Vec<OracleRun>, OracleError> {
    run_batch_cached_on(Pin::of_caller(), dir, jobs)
}

fn run_batch_cached_on(pin: Pin, dir: &Path, jobs: &[Job]) -> Result<Vec<OracleRun>, OracleError> {
    let Some(stamp) = oracle_stamp(pin) else {
        return run_batch_on(pin, jobs);
    };
    let dir = &results_dir(pin, &pin_cache(pin, dir), &stamp)?;
    let inputs: Vec<String> = jobs
        .iter()
        .map(|j| serde_json::to_string(j).expect("inputs always serialize"))
        .collect();
    let paths: Vec<PathBuf> = inputs
        .iter()
        .map(|input| {
            let mut h = DefaultHasher::new();
            (&stamp, input).hash(&mut h);
            dir.join(format!("{:016x}-{}.json", h.finish(), input.len()))
        })
        .collect();
    let mut results: Vec<Option<OracleRun>> = paths
        .iter()
        .zip(&inputs)
        .map(|(path, input)| read_entry(path, &stamp, input))
        .collect();
    let missing: Vec<usize> = (0..jobs.len()).filter(|&i| results[i].is_none()).collect();
    if !missing.is_empty() {
        let batch: Vec<Job> = missing.iter().map(|&i| jobs[i].clone()).collect();
        let output: serde_json::Value = call(pin, &BatchInput { batch: &batch })?;
        let fresh = output["results"]
            .as_array()
            .filter(|r| r.len() == batch.len())
            .ok_or_else(|| OracleError::Output(format!("not {} results", batch.len())))?;
        for (&i, run) in missing.iter().zip(fresh) {
            let entry = Entry {
                stamp: stamp.clone(),
                input: inputs[i].clone(),
                output: run.clone(),
            };
            // A failed write only costs a later rerun; a temporary file and a rename keep
            // concurrent test processes from reading half an entry.
            let tmp = paths[i].with_extension(format!("tmp{}", std::process::id()));
            if std::fs::write(&tmp, serde_json::to_vec(&entry).expect("entries serialize")).is_ok()
            {
                let _ = std::fs::rename(&tmp, &paths[i]);
            }
            results[i] = Some(
                serde_json::from_value(run.clone())
                    .map_err(|e| OracleError::Output(e.to_string()))?,
            );
        }
    }
    Ok(results.into_iter().map(|r| r.expect("filled")).collect())
}

/// The results directory for this oracle stamp, `<dir>/results-<stamp>`. The first call in a
/// process removes the other stamps' directories (and loose entries from before stamps had
/// their own), so the cache holds one oracle's results however often Showdown or the driver
/// changes.
fn results_dir(pin: Pin, dir: &Path, stamp: &str) -> Result<PathBuf, OracleError> {
    let current = format!("results-{stamp}");
    let path = dir.join(&current);
    std::fs::create_dir_all(&path).map_err(|e| OracleError::Driver(format!("{path:?}: {e}")))?;
    static PRUNED: [std::sync::Once; 2] = [const { std::sync::Once::new() }; 2];
    PRUNED[pin.index()].call_once(|| {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("results-") && name != current {
                let _ = std::fs::remove_dir_all(entry.path());
            } else if is_loose_entry(&name) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    });
    Ok(path)
}

/// An entry file name from before stamps had their own directories: `<16 hex>-<length>.json`, or
/// such an entry's temporary file. Nothing else in a cache directory is ever removed.
fn is_loose_entry(name: &str) -> bool {
    let Some((hash, rest)) = name.split_once('-') else {
        return false;
    };
    let length = rest.split('.').next().unwrap_or("");
    hash.len() == 16
        && hash.bytes().all(|b| b.is_ascii_hexdigit())
        && !length.is_empty()
        && length.bytes().all(|b| b.is_ascii_digit())
        && (rest.ends_with(".json") || rest.contains(".tmp"))
}

/// A 128-bit digest of a battle as the comparison tests see it: every step's state dump and
/// decision (serialized as the tests compare them), then Showdown's error, if any. The engine's
/// states digest the same way (with no error), so equal digests mean the engine matched
/// Showdown at every step.
#[derive(Clone)]
pub struct Digest([DefaultHasher; 2]);

impl Default for Digest {
    fn default() -> Self {
        let mut second = DefaultHasher::new();
        "second half".hash(&mut second);
        Digest([DefaultHasher::new(), second])
    }
}

impl Digest {
    pub fn step(&mut self, dump: &StateDump, decision: &Decision) {
        let text = serde_json::to_string(&(dump, decision)).expect("dumps serialize");
        for h in &mut self.0 {
            text.hash(h);
        }
    }

    pub fn finish(mut self, error: Option<&str>) -> u128 {
        for h in &mut self.0 {
            error.hash(h);
        }
        (u128::from(self.0[0].finish()) << 64) | u128::from(self.0[1].finish())
    }

    /// The digest of a Showdown run.
    pub fn of_run(run: &OracleRun) -> u128 {
        let mut digest = Digest::default();
        for (dump, decision) in run.dumps.iter().zip(&run.decisions) {
            digest.step(dump, decision);
        }
        digest.finish(run.error.as_deref())
    }
}

/// For tests that compare many battles which mostly repeat from run to run (the random battles
/// and sweeps, whose choices come from the engine): runs in Showdown only the battles whose
/// `engine_digests` (see [`Digest`]) differ from the digest of Showdown's run saved under `name`
/// for the same input and oracle (see [`run_batch_cached`] for the stamp), and returns `None`
/// for each battle that matched. Only digests are kept (one small file per `name`, holding the
/// current batch), so a sweep's cache stays small. A battle that differs always gets a fresh run,
/// so its report is the same as without the cache. `ORACLE_CACHE` applies as for
/// [`run_batch_cached`].
#[track_caller]
pub fn run_batch_unless_matched(
    name: &str,
    jobs: &[Job],
    engine_digests: &[u128],
) -> Result<Vec<Option<OracleRun>>, OracleError> {
    let pin = Pin::of_caller();
    match cache_dir() {
        Some(dir) => run_batch_unless_matched_on(pin, &dir, name, jobs, engine_digests),
        None => Ok(run_batch_on(pin, jobs)?.into_iter().map(Some).collect()),
    }
}

/// [`run_batch_unless_matched`] with the cache in `dir`.
#[track_caller]
pub fn run_batch_unless_matched_in(
    dir: &Path,
    name: &str,
    jobs: &[Job],
    engine_digests: &[u128],
) -> Result<Vec<Option<OracleRun>>, OracleError> {
    run_batch_unless_matched_on(Pin::of_caller(), dir, name, jobs, engine_digests)
}

fn run_batch_unless_matched_on(
    pin: Pin,
    dir: &Path,
    name: &str,
    jobs: &[Job],
    engine_digests: &[u128],
) -> Result<Vec<Option<OracleRun>>, OracleError> {
    assert_eq!(jobs.len(), engine_digests.len());
    let Some(stamp) = oracle_stamp(pin) else {
        return Ok(run_batch_on(pin, jobs)?.into_iter().map(Some).collect());
    };
    let dir = pin_cache(pin, dir).join("digests");
    std::fs::create_dir_all(&dir).map_err(|e| OracleError::Driver(format!("{dir:?}: {e}")))?;
    let file: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let path = dir.join(format!("{file}.json"));
    let saved: std::collections::HashMap<String, String> = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let keys: Vec<String> = jobs
        .iter()
        .map(|job| {
            let input = serde_json::to_string(job).expect("inputs always serialize");
            let mut h = DefaultHasher::new();
            (&stamp, &input).hash(&mut h);
            format!("{:016x}-{}", h.finish(), input.len())
        })
        .collect();
    let digest_text = |d: u128| format!("{d:032x}");
    let stale: Vec<usize> = (0..jobs.len())
        .filter(|&i| saved.get(&keys[i]) != Some(&digest_text(engine_digests[i])))
        .collect();
    let mut results: Vec<Option<OracleRun>> = vec![None; jobs.len()];
    let mut current: std::collections::HashMap<String, String> = keys
        .iter()
        .filter_map(|k| saved.get(k).map(|d| (k.clone(), d.clone())))
        .collect();
    if !stale.is_empty() {
        let batch: Vec<Job> = stale.iter().map(|&i| jobs[i].clone()).collect();
        for (&i, run) in stale.iter().zip(run_batch_on(pin, &batch)?) {
            current.insert(keys[i].clone(), digest_text(Digest::of_run(&run)));
            results[i] = Some(run);
        }
        // As in run_batch_cached: a failed write only costs a rerun.
        let tmp = path.with_extension(format!("tmp{}", std::process::id()));
        if std::fs::write(&tmp, serde_json::to_vec(&current).expect("maps serialize")).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
    Ok(results)
}

#[derive(Serialize, Deserialize)]
struct Entry {
    stamp: String,
    input: String,
    output: serde_json::Value,
}

/// The cached result at `path`, if it was made by this oracle for exactly this input.
fn read_entry(path: &Path, stamp: &str, input: &str) -> Option<OracleRun> {
    let entry: Entry = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    if entry.stamp != stamp || entry.input != input {
        return None;
    }
    serde_json::from_value(entry.output).ok()
}

/// The JavaScript runtime the driver runs in: `NODE` if set, otherwise Bun if it runs, otherwise
/// Node.
fn runtime() -> &'static str {
    static RUNTIME: OnceLock<String> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        std::env::var("NODE").unwrap_or_else(|_| {
            let bun = Command::new("bun").arg("--version").output();
            if bun.is_ok_and(|out| out.status.success()) {
                "bun".to_string()
            } else {
                "node".to_string()
            }
        })
    })
}

/// What the oracle's results depend on besides the input (see [`run_batch_cached`]).
fn oracle_stamp(pin: Pin) -> Option<String> {
    static STAMPS: [OnceLock<Option<String>>; 2] = [const { OnceLock::new() }; 2];
    STAMPS[pin.index()]
        .get_or_init(|| {
            let mut stamp = String::new();
            let driver = driver_path();
            stamp += &std::fs::read_to_string(&driver).unwrap_or_default();
            let node = runtime();
            if let Ok(out) = Command::new(node).arg("--version").output() {
                stamp += &format!("\n{node} {}", String::from_utf8_lossy(&out.stdout));
            }
            let dist = showdown_dist(pin).ok()?;
            let mut files = Vec::new();
            list_files(&dist, &dist, &mut files);
            if files.is_empty() {
                // Without the build to stamp, nothing may be cached.
                return None;
            }
            files.sort();
            for line in files {
                stamp += &line;
            }
            // The stamp itself can be long; entries keep its hash.
            let mut h = DefaultHasher::new();
            stamp.hash(&mut h);
            Some(format!("{:016x}-{}", h.finish(), stamp.len()))
        })
        .clone()
}

/// The built Showdown a pin's driver loads (its `dist`), as `tools/showdown-root.js` finds it:
/// the pin's submodule in this checkout, or, in a git worktree without its own build (submodules
/// are not initialised in new worktrees), in the main checkout. While the two pins are the same
/// commit, [`Pin::All`] without a build of its own uses [`Pin::Sleek`]'s.
fn showdown_dist(pin: Pin) -> Result<PathBuf, String> {
    static DISTS: [OnceLock<Result<PathBuf, String>>; 2] = [const { OnceLock::new() }; 2];
    DISTS[pin.index()]
        .get_or_init(|| {
            let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
            // engine-all's build counts only at its pin's commit (the submodule's HEAD): once
            // the pins are equal again, a stale `all` build in the main checkout is passed over
            // for sleek's (tools/showdown-root.js does the same).
            let at_pin = |dist: &Path| {
                pin != Pin::All || {
                    let checkout = dist.parent().unwrap_or(dist);
                    let head = submodule_head(checkout);
                    head.is_some() && head == git(&repo, &["rev-parse", &format!(":{}", pin.dir())])
                }
            };
            let built = |dist: &Path| dist.join("sim").exists() && at_pin(dist);
            let local = repo.join(pin.dir()).join("dist");
            if built(&local) {
                return Ok(local);
            }
            let main = git(
                &repo,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            )
            .and_then(|common| Path::new(&common).parent().map(Path::to_path_buf))
            .map(|root| root.join(pin.dir()).join("dist"));
            if let Some(main) = main.as_ref().filter(|m| built(m)) {
                return Ok(main.clone());
            }
            match pin {
                Pin::Sleek => Ok(main.unwrap_or(local)),
                Pin::All => {
                    let commit = |p: Pin| git(&repo, &["rev-parse", &format!(":{}", p.dir())]);
                    let (all, sleek) = (commit(Pin::All), commit(Pin::Sleek));
                    if all.is_some() && all == sleek {
                        showdown_dist(Pin::Sleek)
                    } else {
                        Err(format!(
                            "engine-all's Showdown ({} at {}) is not built in this checkout or \
                             the main one, and sleek's pin is another commit ({}): run \
                             scripts/setup-showdown.sh",
                            Pin::All.dir(),
                            all.as_deref().unwrap_or("?"),
                            sleek.as_deref().unwrap_or("?"),
                        ))
                    }
                }
            }
        })
        .clone()
}

/// A git command's trimmed output in `dir`, or `None` if it failed.
/// The commit a Showdown checkout (a submodule) is at. Run with git's repository variables
/// cleared: inside a git hook GIT_DIR names the outer repository and would win over `dir`.
fn submodule_head(dir: &Path) -> Option<String> {
    let out = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_WORK_TREE")
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Every file under `dir` as "path size mtime" lines, with paths relative to `base` (a mutation
/// check's copy of the repo links the same Showdown under another path).
fn list_files(base: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            list_files(base, &path, out);
        } else {
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            let relative = path.strip_prefix(base).unwrap_or(&path);
            out.push(format!(
                "\n{} {} {modified}",
                relative.display(),
                meta.len()
            ));
        }
    }
}

fn call<I: Serialize, O: serde::de::DeserializeOwned>(
    pin: Pin,
    input: &I,
) -> Result<O, OracleError> {
    let dist = showdown_dist(pin).map_err(OracleError::Driver)?;
    let mut child = Command::new(runtime())
        .arg(driver_path())
        .env("SHOWDOWN_DIST", dist)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| OracleError::Driver(e.to_string()))?;
    let input = serde_json::to_vec(input).expect("inputs always serialize");
    // A driver that dies early closes its input; its exit status and stderr explain why, so a
    // failed write is only reported if the driver went on to succeed.
    let written = child
        .stdin
        .take()
        .expect("stdin is piped")
        .write_all(&input);
    let output = child
        .wait_with_output()
        .map_err(|e| OracleError::Driver(e.to_string()))?;
    if !output.status.success() {
        return Err(OracleError::Driver(
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ));
    }
    written.map_err(|e| OracleError::Driver(e.to_string()))?;
    serde_json::from_slice(&output.stdout).map_err(|e| OracleError::Output(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_calling_crate_picks_the_pin() {
        assert_eq!(Pin::of_caller(), Pin::Sleek);
        assert_eq!(
            Pin::of_file("crates/engine-all/tests/scenarios_vs_showdown.rs"),
            Pin::All
        );
        assert_eq!(Pin::of_file("crates/engine-all/src/dex.rs"), Pin::All);
        assert_eq!(
            Pin::of_file("/work/repo/target/mutants/1/crates/engine-all/tests/a.rs"),
            Pin::All
        );
        assert_eq!(
            Pin::of_file("crates/engine/tests/scenarios_vs_showdown.rs"),
            Pin::Sleek
        );
    }

    #[test]
    fn engine_alls_showdown_is_at_its_pin() {
        // Whichever build showdown_dist picks for engine-all (this checkout's, the main
        // checkout's, or sleek's while the pins are equal) is a checkout of the `all` pin's
        // commit: a stale build is passed over.
        let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let Ok(dist) = showdown_dist(Pin::All) else {
            return;
        };
        let head = submodule_head(dist.parent().unwrap());
        let pin = git(&repo, &["rev-parse", &format!(":{}", Pin::All.dir())]);
        assert_eq!(head, pin, "{}", dist.display());
    }

    #[test]
    fn a_new_stamp_removes_only_old_cache_entries() {
        let dir = std::env::temp_dir().join(format!("oracle-prune-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("results-old")).unwrap();
        std::fs::create_dir_all(dir.join("digests")).unwrap();
        for name in [
            "0123456789abcdef-42.json",
            "0123456789abcdef-42.tmp7",
            "job.json",
        ] {
            std::fs::write(dir.join(name), "{}").unwrap();
        }
        let current = results_dir(Pin::Sleek, &dir, "new").unwrap();
        let mut left: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["digests", "job.json", "results-new"]);
        assert_eq!(current, dir.join("results-new"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
