'use strict';
/**
 * Where the built Showdown is, for each of the two pins (scripts/setup-showdown.sh builds them):
 *
 *   sleek  vendor/pokemon-showdown  crates/engine, data/<format>.json
 *   all    vendor/showdown-all      crates/engine-all, data/all/
 *
 * A pin's checkout is this repository's, or, in a git worktree without its own build (submodules
 * are not initialised in new worktrees), the main checkout's. While the two pins are the same
 * commit, `all` without a build of its own uses `sleek`'s; an `all` build counts only at the
 * `all` pin's commit (the submodule's HEAD), so a stale one left in the main checkout is passed
 * over. crates/oracle (showdown_dist) finds them the same way and hands the driver its choice in
 * SHOWDOWN_DIST.
 *
 *   const {showdownRoot} = require('../showdown-root');
 *   showdownRoot('all')      // the checkout's directory (dist/ is inside it)
 *
 * Without an argument, the pin is SHOWDOWN_PIN (`sleek` or `all`), or `sleek`.
 */

const fs = require('fs');
const path = require('path');
const {execFileSync} = require('child_process');

const ROOT = path.join(__dirname, '..');
const PINS = {sleek: 'vendor/pokemon-showdown', all: 'vendor/showdown-all'};

function git(...args) {
	try {
		return execFileSync('git', args, {cwd: ROOT, encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore']}).trim();
	} catch {
		return null;
	}
}

/** The commit each pin's submodule is recorded at (the index's gitlink), or null. */
function pinCommit(pin) {
	return git('rev-parse', `:${PINS[pin]}`);
}

/** Whether the two pins are different commits. */
function pinsDiffer() {
	return pinCommit('all') !== pinCommit('sleek');
}

const found = {};

function showdownRoot(pin = process.env.SHOWDOWN_PIN || 'sleek') {
	if (!PINS[pin]) throw new Error(`unknown Showdown pin ${pin} (sleek or all)`);
	if (found[pin]) return found[pin];
	// engine-all's build counts only at its pin's commit: once the pins are equal again,
	// a checkout may still hold an older `all` build (the main checkout's de9d7f9), and sleek's
	// build is the right one.
	// (Without git's repository variables: inside a git hook GIT_DIR names the outer repository.)
	const env = {...process.env};
	for (const name of ['GIT_DIR', 'GIT_INDEX_FILE', 'GIT_WORK_TREE']) delete env[name];
	const atPin = dir => pin !== 'all' ||
		execFileSync('git', ['-C', dir, 'rev-parse', 'HEAD'], {encoding: 'utf8', env, stdio: ['ignore', 'pipe', 'ignore']})
			.trim() === pinCommit('all');
	const built = dir => fs.existsSync(path.join(dir, 'dist', 'sim')) && (() => {
		try {
			return atPin(dir);
		} catch {
			return false;
		}
	})();
	const local = path.join(ROOT, PINS[pin]);
	let root = null;
	if (built(local)) {
		root = local;
	} else {
		const common = git('rev-parse', '--path-format=absolute', '--git-common-dir');
		const main = common && path.join(path.dirname(common), PINS[pin]);
		if (main && built(main)) {
			root = main;
		} else if (pin === 'sleek') {
			root = main || local;
		} else if (!pinsDiffer()) {
			root = showdownRoot('sleek');
		} else {
			throw new Error(
				`engine-all's Showdown (${PINS.all} at ${pinCommit('all')}) is not built in this checkout ` +
				`or the main one, and sleek's pin is another commit (${pinCommit('sleek')}): run ` +
				'scripts/setup-showdown.sh'
			);
		}
	}
	found[pin] = root;
	return root;
}

module.exports = {showdownRoot, pinCommit, pinsDiffer, PINS};
